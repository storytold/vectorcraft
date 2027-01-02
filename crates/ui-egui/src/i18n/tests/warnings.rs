//! The warnings that opening, importing, exporting and other commands report, read from the sources for the list of
//! untranslated messages ([`untranslated_report`]).

use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// What stands before a warning added to a list.
const LIST_MARKERS: &[&str] = &[
    "warnings.push(",
    "warnings.extend(",
    "warnings.insert(0, ",
    "warnings = ",
    "warning.get_or_insert(",
    "warning = ",
    "notes.push(",
    "notes.extend(",
    "notes.insert(0, ",
    "notes = ",
    "notes: Vec<String> = ",
    "notes: Vec<_> = ",
    // The styles with a pattern, of which `ListedStyles` makes one warning.
    "losses.patterned.push(",
];

/// What stands before warnings in a field or command reply, or before the type of a local that holds them.
const FIELD_MARKERS: &[&str] = &[
    "warnings: ",
    "warning: ",
    "note: ",
    "[\"warning\"] = ",
    "[\"warnings\"] = ",
    "\"warning\":",
    "\"warnings\":",
    "\"warning\".into(),",
    "\"warnings\".into(),",
];

/// What stands before a warning given to a helper.
const CALL_MARKERS: &[&str] = &["warn(", "note(", "Note::loss(", "Note::setting("];

/// What stands before an error's text, where it can be a call of a function that makes the text.
const ERROR_MARKERS: &[&str] = &["Err(", ".ok_or(", ".ok_or_else(|| ", ".map_err(|_| ", ".map_err(|e| "];

/// The folders in `apps` whose messages [`app_messages`] lists.
const APPS: &[&str] = &["vectorcraft", "vectorcraft-web"];

/// What stands before a message that an app shows in the status bar, or gives to the interface to show there.
const STATUS_MARKERS: &[&str] = &[".status(", ".status_first(", ".status = ", "let message = ", "report_open_error(", "notice("];

/// The files of [`APPS`] whose errors the interface shows, by the start of their path in `src`. The errors of the other
/// files go to the log or the terminal.
const SHOWN_ERRORS: &[&str] = &["clipboard", "host_services", "printing", "windows_clipboard"];

/// Calls whose arguments are no warnings: tests of a text, separators, errors, checks, the log, the contents of a file that
/// is written, and the interface strings that [`tl_literals`] lists.
const UNSHOWN_ARGUMENTS: &[&str] = &[
    "log::debug!(",
    "log::error!(",
    "log::info!(",
    "log::warn!(",
    "eprintln!(",
    "write!(",
    "writeln!(",
    "tl!(",
    "tl_later!(",
    "tr(",
    ".contains(",
    ".starts_with(",
    ".ends_with(",
    ".strip_prefix(",
    ".strip_suffix(",
    ".split(",
    ".split_once(",
    ".find(",
    ".replace(",
    ".join(",
    ".expect(",
    ".get(",
    "Err(",
    "assert!(",
    "assert_eq!(",
    "panic!(",
];

/// The warnings in the sources of [`MESSAGE_CRATES`] as catalog templates (see [`warnings_of`]).
pub(super) fn warning_literals() -> BTreeSet<String> {
    warning_literals_in(MESSAGE_CRATES)
}

/// The warnings of [`warning_literals`] in the crates `names` alone.
fn warning_literals_in(names: &[&str]) -> BTreeSet<String> {
    let crates = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("..");
    let sources: Vec<(usize, String)> = names
        .iter()
        .enumerate()
        .flat_map(|(krate, name)| undo_sources(&crates.join(name).join("src")).into_iter().map(move |text| (krate, text)))
        .collect();
    warnings_of(&sources)
}

/// The warnings in `sources`, each one the number of its crate and its text without comments and test modules: the
/// sentences in warning lists, fields, helper calls, functions that return warnings ([`makes_warnings`]), and the
/// arguments given to a `warning`, `note` or `notice` parameter. The text of an error that a function makes is read too
/// ([`Scan::read_error`]). A constant or a table stands for its text, a local for the values it can hold, and a call for
/// the text that its function or closure returns.
fn warnings_of(sources: &[(usize, String)]) -> BTreeSet<String> {
    let scan = Scan::new(sources);
    let mut found = Found::default();
    for (file, (_, text)) in sources.iter().enumerate() {
        for expr in marked(text) {
            scan.read(file, expr, true, &mut found);
        }
        for f in scan.fns.iter().filter(|f| f.file == file && makes_warnings(f)) {
            scan.read(file, f.body, false, &mut found);
        }
        for made in after_markers(text, ERROR_MARKERS) {
            scan.read_error(file, made, &mut found);
        }
    }
    let literals: Vec<_> = sources.iter().map(|(_, text)| literal_spans(text)).collect();
    for (f, at) in scan.fns.iter().filter_map(|f| Some((f, f.warning?))) {
        let krate = sources[f.file].0;
        // A name that many functions share does not tell which one is called.
        if scan.fns.iter().filter(|g| g.name == f.name && sources[g.file].0 == krate).count() >= 3 {
            continue;
        }
        for (file, (_, text)) in sources.iter().enumerate().filter(|(_, (of, _))| *of == krate) {
            for (_, warning) in arguments_at(text, f, at).into_iter().filter(|&(call, _)| !within(&literals[file], call)) {
                scan.read(file, warning, true, &mut found);
            }
        }
    }
    found.messages
}

/// The messages that the desktop and the browser app show: the statuses they set ([`statuses_of`]), and the errors in the
/// files of [`SHOWN_ERRORS`].
pub(super) fn app_messages() -> BTreeSet<String> {
    let apps = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut sources = Vec::new();
    let mut messages = BTreeSet::new();
    for (krate, app) in APPS.iter().enumerate() {
        let src = apps.join(app).join("src");
        for (path, code) in rust_sources(vec![src.clone()]) {
            let code = without_test_fns(&without_comments(&code));
            let in_src = path.strip_prefix(&src).ok().and_then(|path| path.to_str()).unwrap_or("");
            if SHOWN_ERRORS.iter().any(|start| in_src.starts_with(start)) {
                let mut consts: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for (name, value) in str_consts(&code) {
                    consts.entry(name).or_default().push(value);
                }
                messages.extend(marked_source_messages(&code, &["Err(", "ok_or(", "ok_or_else(|| ", "Error::other("], &[], &consts));
            }
            sources.push((krate, code));
        }
    }
    messages.extend(statuses_of(&sources));
    messages
}

/// The messages after [`STATUS_MARKERS`] in `sources`, which are as [`warnings_of`] takes them.
fn statuses_of(sources: &[(usize, String)]) -> BTreeSet<String> {
    let scan = Scan::new(sources);
    let mut found = Found::default();
    for (file, (_, text)) in sources.iter().enumerate() {
        for shown in after_markers(text, STATUS_MARKERS) {
            scan.read(file, shown, true, &mut found);
        }
    }
    found.messages
}

/// `code`, which holds no comments, without the test functions outside its test module. A `#[test]` in a literal is text.
pub(super) fn without_test_fns(code: &str) -> String {
    if !code.contains("#[test]") {
        return code.to_string();
    }
    let spans = literal_spans(code);
    let mut out = String::with_capacity(code.len());
    let mut kept = 0;
    for (at, _) in code.match_indices("#[test]").filter(|&(at, _)| !within(&spans, at)) {
        let Some((open, _)) = code[at..].match_indices('{').map(|(n, c)| (at + n, c)).find(|&(open, _)| !within(&spans, open)) else { break };
        if at >= kept {
            out.push_str(&code[kept..at]);
            kept = open + block_len(&code[open..]);
        }
    }
    out + &code[kept..]
}

/// The statement or the arguments after each of `markers` in `text`, outside its literals. A marker that starts with a
/// name is not read where it ends a longer name or declares a function.
fn after_markers<'a>(text: &'a str, markers: &[&str]) -> Vec<&'a str> {
    let spans = literal_spans(text);
    let whole = |at: usize, marker: &str| !marker.starts_with(is_ident) || !text[..at].ends_with(is_ident) && !text[..at].ends_with("fn ");
    let found = markers.iter().flat_map(|m| text.match_indices(m)).filter(|&(at, m)| whole(at, m) && !within(&spans, at));
    found.map(|(at, m)| statement(&text[at + m.len()..])).collect()
}

/// The expressions at each marker in `text`. A quoted field marker can start at the opening quote of a literal.
fn marked(text: &str) -> Vec<&str> {
    let spans = literal_spans(text);
    let at_call = |at: usize| !text[..at].ends_with(is_ident) && !text[..at].ends_with("fn ");
    let lists = LIST_MARKERS.iter().flat_map(|m| text.match_indices(m));
    let calls = CALL_MARKERS.iter().flat_map(|m| text.match_indices(m)).filter(|&(at, _)| at_call(at));
    let at_field = |&(at, marker): &(usize, &str)| {
        if marker.ends_with(".into(),") && !text[..at].trim_end().ends_with("insert(") {
            return false;
        }
        if marker.starts_with('"') { spans.binary_search_by_key(&at, |&(start, _)| start).is_ok() } else { !within(&spans, at) }
    };
    let fields = FIELD_MARKERS.iter().flat_map(|m| text.match_indices(m)).filter(at_field);
    let shown = |&(at, _): &(usize, &str)| !within(&spans, at);
    let whole = lists.chain(calls).filter(shown).map(|(at, m)| statement(&text[at + m.len()..]));
    whole.chain(fields.map(|(at, m)| first_argument(&text[at + m.len()..]))).collect()
}

/// The first value in `text`, up to its first top-level comma or the end of the list.
fn first_argument(text: &str) -> &str {
    let (commas, end) = top_level(text);
    text[..commas.first().copied().unwrap_or(end)].trim()
}

/// Whether `f` returns warnings: its name is or ends in `warning`, `warnings`, `note` or `notes`, and it returns text.
fn makes_warnings(f: &SourceFn) -> bool {
    let last = f.name.rsplit('_').next().unwrap_or("");
    ["warning", "warnings", "note", "notes"].contains(&last) && returns_text(f)
}

/// Whether `f` returns a string, a list of strings or a PDF export's `Note`.
fn returns_text(f: &SourceFn) -> bool {
    ["String", "str", "Note"].iter().any(|t| holds_ascii_word(f.returns, t))
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `at` is in one of `spans`, which are in order and do not overlap.
fn within(spans: &[(usize, usize)], at: usize) -> bool {
    let k = spans.partition_point(|&(start, _)| start <= at);
    k > 0 && at < spans[k - 1].1
}

/// The values of constants by name.
type Consts<'a> = BTreeMap<&'a str, Vec<Const<'a>>>;

/// A constant that holds strings.
#[derive(Clone, Copy)]
struct Const<'a> {
    /// The number of the file that declares it.
    file: usize,
    /// The type or trait that it belongs to, if any.
    owner: Option<&'a str>,
    value: &'a str,
}

/// The sources with what they declare.
struct Scan<'a> {
    sources: &'a [(usize, String)],
    fns: Vec<SourceFn<'a>>,
    /// The functions that return text, by crate and name, as positions in `fns`.
    named: BTreeMap<(usize, &'a str), Vec<usize>>,
    consts: Consts<'a>,
}

/// The messages found, and the expressions read, by their address and length, so that none is read twice.
#[derive(Default)]
struct Found {
    messages: BTreeSet<String>,
    read: BTreeSet<(usize, usize)>,
}

impl<'a> Scan<'a> {
    fn new(sources: &'a [(usize, String)]) -> Self {
        let fns: Vec<SourceFn> = sources.iter().enumerate().flat_map(|(i, (_, text))| source_fns(i, text)).collect();
        let mut named: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (i, f) in fns.iter().enumerate().filter(|(_, f)| returns_text(f)) {
            named.entry((sources[f.file].0, f.name)).or_default().push(i);
        }
        let mut consts = Consts::new();
        for (file, (_, text)) in sources.iter().enumerate() {
            for (name, owner, value) in const_values(text) {
                consts.entry(name).or_default().push(Const { file, owner, value });
            }
        }
        Self { sources, fns, named, consts }
    }

    /// Adds the sentences of `expr`, a part of file `file`, to `found`, with those of the constants it names. With
    /// `follow`, the locals and the functions it names are read too.
    fn read(&self, file: usize, expr: &'a str, follow: bool, found: &mut Found) {
        if !found.read.insert((expr.as_ptr() as usize, expr.len())) {
            return;
        }
        let spans = literal_spans(expr);
        let written = written_spans(expr, &spans);
        let mut unshown = unshown_spans(expr, &spans);
        let unread: Vec<_> = unshown.iter().chain(&spans).copied().collect();
        unshown.extend(&written);
        for (start, end, text) in joined_literals(expr, &spans) {
            found.messages.extend(shown_text(expr, start, end, &text, &unshown));
            unshown.push((start, end));
        }
        for &(start, end) in &spans {
            if let Some(text) = leading_text(&expr[start..end]) {
                let mut text = self.with_constants(file, text);
                if !is_sentence(&text) && expr[..start].trim_end().ends_with("format!(") {
                    text = self.with_written_constants(file, &text, &expr[end..]);
                }
                found.messages.extend(shown_text(expr, start, end, &text, &unshown));
            }
        }
        for (at, name) in words(expr).filter(|&(at, _)| !holds(&unread, at)) {
            if name.len() > 2 && !name.contains(|c: char| c.is_ascii_lowercase()) {
                for named in self.values_of(file, type_before(&expr[..at]), name) {
                    self.read(named.file, named.value, false, found);
                }
            } else if follow && !holds(&written, at) && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') {
                self.follow(file, expr, at, name, found);
            }
        }
    }

    /// `text`, a literal of file `file`, with the text of each constant that it names in braces (`{TOO_DEEP}`) in place of the
    /// name, as the message shows it.
    fn with_constants(&self, file: usize, text: String) -> String {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            let named = after.split_once('}').filter(|(name, _)| name.len() > 2 && name.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
            let value = named.and_then(|(name, _)| self.constant_text(file, name));
            out += before;
            match (named, value) {
                (Some((_, after)), Some(value)) => {
                    out += &as_literal_key(&value);
                    rest = after;
                }
                _ => {
                    out.push('{');
                    rest = after;
                }
            }
        }
        out + rest
    }

    /// `text`, the template of a `format!` in file `file`, with the text of each constant among the values in `after`, the code
    /// after the template, in place of its `{}`.
    fn with_written_constants(&self, file: usize, text: &str, after: &str) -> String {
        let mut values = arguments(after).into_iter().skip(1);
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('{') {
            out += before;
            let Some((name, tail)) = after.split_once('}').filter(|_| !after.starts_with('{')) else {
                // A literal brace, or one that nothing closes.
                let brace = if after.starts_with('{') { "{{" } else { "{" };
                out += brace;
                rest = &after[brace.len() - 1..];
                continue;
            };
            let value = if name.is_empty() || name.starts_with(':') { values.next() } else { None };
            match value.filter(|_| name.is_empty()).and_then(|value| self.constant_text(file, value)) {
                Some(constant) => out += &as_literal_key(&constant),
                None => out += &format!("{{{name}}}"),
            }
            rest = tail;
        }
        out + rest
    }

    /// The text of the constant that `path` names in file `file`; `None` for any other expression.
    fn constant_text(&self, file: usize, path: &str) -> Option<String> {
        let path = path.trim_start_matches('&');
        let before = path.trim_end_matches(is_ident);
        let name = &path[before.len()..];
        if name.len() < 3 || name.contains(|c: char| c.is_ascii_lowercase()) || before.contains(|c| !is_ident(c) && c != ':') {
            return None;
        }
        leading_text(self.values_of(file, type_before(before), name).first()?.value.trim_start())
    }

    /// Reads what the word `name` at `at` of `expr` stands for: the function or the local closure it calls, or the values
    /// of a local.
    fn follow(&self, file: usize, expr: &'a str, at: usize, name: &str, found: &mut Found) {
        let after = &expr[at + name.len()..];
        let is_call = after.starts_with('(');
        if is_call && self.named.contains_key(&(self.sources[file].0, name)) {
            for f in self.called(file, name) {
                self.read(f.file, f.body, false, found);
            }
        } else if !after.starts_with(['!', ':']) && !expr[..at].ends_with('.') {
            let text = self.sources[file].1.as_str();
            let at = expr.as_ptr() as usize - text.as_ptr() as usize + at;
            for value in self.local_values(file, text, at, name) {
                let is_closure = value.trim_start().trim_start_matches("move ").starts_with('|');
                if !is_call || is_closure {
                    self.read(file, value, true, found);
                }
            }
        }
    }

    /// The functions returning text that a call of `name` in file `file` can mean: those of the file, else those of its
    /// crate. A name that many functions share, such as `name`, does not tell which one is called.
    fn called(&self, file: usize, name: &str) -> Vec<&SourceFn<'a>> {
        let named = self.named.get(&(self.sources[file].0, name)).map_or(&[][..], Vec::as_slice);
        if named.len() >= 3 {
            return Vec::new();
        }
        let any_here = named.iter().any(|&i| self.fns[i].file == file);
        named.iter().map(|&i| &self.fns[i]).filter(|f| !any_here || f.file == file).collect()
    }

    /// Reads the text of an error, `made`, when it starts with a call of a function that returns the text itself
    /// (`Err(too_large(n))`). A function that returns a `Result` or an `Option` has its own errors.
    fn read_error(&self, file: usize, made: &'a str, found: &mut Found) {
        let path = &made[..made.find(|c| !is_ident(c) && c != ':').unwrap_or(made.len())];
        if !made[path.len()..].starts_with('(') {
            return;
        }
        let returns_the_text = |f: &&SourceFn| !["Result", "Option"].iter().any(|t| holds_ascii_word(f.returns, t));
        for f in self.called(file, path.rsplit("::").next().unwrap_or("")).into_iter().filter(returns_the_text) {
            self.read(f.file, f.body, true, found);
        }
    }

    /// The constants `name` that file `file` can mean: its own, else those of its crate, else every one. After a type
    /// (`Kind::ALL`, see [`type_before`]) only those of the type count, and after `Self` those of any type; without one only
    /// those of no type.
    fn values_of(&self, file: usize, of: Option<&str>, name: &str) -> Vec<Const<'a>> {
        let named = self.consts.get(name).map_or(&[][..], Vec::as_slice);
        let meant = |c: &&Const| if of == Some("Self") { c.owner.is_some() } else { c.owner == of };
        let all: Vec<Const> = named.iter().filter(meant).copied().collect();
        let pick = |keep: &dyn Fn(usize) -> bool| all.iter().copied().filter(|c| keep(c.file)).collect::<Vec<_>>();
        let own = pick(&|f| f == file);
        let in_crate = if own.is_empty() { pick(&|f| self.sources[f].0 == self.sources[file].0) } else { own };
        if in_crate.is_empty() { all } else { in_crate }
    }

    /// The values of `name` at `at` in file `file`: its nearest binding in the function and any assignments since it.
    fn local_values(&self, file: usize, text: &'a str, at: usize, name: &str) -> Vec<&'a str> {
        let starts = self.fns.iter().filter(|f| f.file == file).map(|f| (f.body.as_ptr() as usize - text.as_ptr() as usize, f.body.len()));
        let Some(start) = starts.filter(|&(start, len)| (start..start + len).contains(&at)).map(|(start, _)| start).max() else {
            return Vec::new();
        };
        let before = &text[start..at];
        let spans = literal_spans(before);
        let mut bindings: Vec<(usize, &str)> = before.rmatch_indices("let ").chain(before.rmatch_indices("for ")).collect();
        bindings.sort_unstable_by_key(|&(at, _)| std::cmp::Reverse(at));
        let binding = bindings
            .into_iter()
            .filter(|&(at, _)| !before[..at].ends_with(is_ident) && !within(&spans, at))
            .find_map(|(at, keyword)| binding_value(&text[start..], at, keyword, name));
        let Some(value) = binding else { return Vec::new() };
        let after = value.as_ptr() as usize - before.as_ptr() as usize + value.len();
        let assigned = before.match_indices(name).filter(|&(at, _)| at >= after && !within(&spans, at));
        std::iter::once(value).chain(assigned.filter_map(|(at, _)| assignment_value(before, at, name.len()))).collect()
    }
}

/// The value bound to `name` by the `let` or `for` at `at`, if its pattern includes the name.
fn binding_value<'a>(text: &'a str, at: usize, keyword: &str, name: &str) -> Option<&'a str> {
    let rest = &text[at + keyword.len()..];
    let is_let = keyword == "let ";
    let equals = if is_let { " = " } else { " in " };
    let end = rest.find(equals)?;
    if rest[..end].contains(';') || !words(&rest[..end]).any(|(_, word)| word == name) {
        return None;
    }
    let value = &rest[end + equals.len()..];
    let is_condition = ["if", "while", "&&"].iter().any(|k| text[..at].trim_end().ends_with(k));
    Some(if is_let && !is_condition { statement(value) } else { before_block(value) })
}

/// The value assigned to the name at `at`, if the name is a local and the operator is `=`.
fn assignment_value(text: &str, at: usize, len: usize) -> Option<&str> {
    let before = &text[..at];
    let prefix = before.trim_end();
    if before.ends_with(is_ident) || prefix.ends_with('.') || matches!(prefix.split_whitespace().next_back(), Some("let" | "mut")) {
        return None;
    }
    let value = text[at + len..].trim_start().strip_prefix('=')?;
    (!value.starts_with(['=', '>'])).then(|| first_argument(value))
}

/// The type that the path `before`, which ends in `::`, ends with (`Kind::`, `Self::`); `None` when it ends with a module,
/// a crate or anything else.
fn type_before(before: &str) -> Option<&str> {
    let path = before.strip_suffix("::")?;
    let name = &path[path.trim_end_matches(is_ident).len()..];
    name.starts_with(|c: char| c.is_ascii_uppercase()).then_some(name)
}

/// The blocks of the `impl`s and the `trait`s in `text`: where each one opens and ends, and the type or the trait.
fn type_blocks(text: &str) -> Vec<(usize, usize, &str)> {
    let starts = text.match_indices("impl").chain(text.match_indices("trait "));
    let item = |at: usize| {
        let line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..at];
        !line.ends_with(is_ident) && line.split_whitespace().all(|word| word == "unsafe" || word.starts_with("pub"))
    };
    let blocks = starts.filter(|&(at, _)| item(at)).filter_map(|(at, keyword)| {
        let after = &text[at + keyword.len()..];
        if after.starts_with(is_ident) && keyword == "impl" {
            return None;
        }
        let open = at + keyword.len() + after.find('{')?;
        let header = after_generics(&text[at + keyword.len()..open]);
        let of = header.rsplit_once(" for ").map_or(header, |(_, of)| of).trim_start();
        let path = of[..of.find(|c| !is_ident(c) && c != ':').unwrap_or(of.len())].trim_end_matches(':');
        Some((open, open + block_len(&text[open..]), path.rsplit("::").next().unwrap_or("")))
    });
    blocks.collect()
}

/// The type or the trait in one of `blocks` whose own item, and no local of a function in it, is at `at` of `text`.
fn owner_at<'a>(text: &str, blocks: &[(usize, usize, &'a str)], at: usize) -> Option<&'a str> {
    let owns = |&&(open, end, _): &&(usize, usize, &str)| {
        (open..end).contains(&at) && {
            let before = &text[open + 1..at];
            let spans = literal_spans(before);
            let braces = |brace: char| before.match_indices(brace).filter(|&(at, _)| !within(&spans, at)).count();
            braces('{') == braces('}')
        }
    };
    blocks.iter().find(owns).map(|&(.., of)| of)
}

/// The constants and statics of `text` that hold strings, alone or in tables: the name, the type or trait they belong to,
/// and the value. A table of a type of its own, such as the options of an export format, holds other texts than warnings,
/// and so does one string named `…_NOTES`, which describes a cutter.
fn const_values(text: &str) -> Vec<(&str, Option<&str>, &str)> {
    let declared = text.match_indices("const ").chain(text.match_indices("static "));
    let blocks = std::cell::OnceCell::new();
    // A constant of a type is indented in its block.
    let owner = |at: usize| {
        let indented = text[..at].rfind('\n').is_some_and(|n| text[n + 1..].starts_with(' '));
        indented.then(|| owner_at(text, blocks.get_or_init(|| type_blocks(text)), at)).flatten()
    };
    declared
        .filter(|&(at, _)| !text[..at].ends_with(is_ident))
        .filter_map(|(at, keyword)| {
            let rest = &text[at + keyword.len()..];
            let (name, rest) = rest.split_at(rest.find(|c| !is_ident(c))?);
            let (of, value) = statement(rest.strip_prefix(':')?).split_once('=')?;
            let describes = name.ends_with("_NOTES") && of.trim() == "&str";
            (holds_ascii_word(of, "str") && !describes).then(|| (name, owner(at), value))
        })
        .collect()
}

/// The words of `text`, literals included, with where each one starts.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split(|c| !is_ident(c)).filter(|word| !word.is_empty()).map(|word| (word.as_ptr() as usize - text.as_ptr() as usize, word))
}

/// `text` up to the block that follows the value of an `if let` or a `for`.
fn before_block(text: &str) -> &str {
    let spans = literal_spans(text);
    let mut depth = 0usize;
    for (at, c) in text.char_indices().filter(|&(at, _)| !within(&spans, at)) {
        match c {
            '{' if depth == 0 => return &text[..at],
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    text
}

/// Whether `at` is in one of `spans`, which may overlap.
fn holds(spans: &[(usize, usize)], at: usize) -> bool {
    spans.iter().any(|&(start, end)| (start..end).contains(&at))
}

/// Where the arguments of each `call` in `expr` outside its literals start.
fn calls_at(expr: &str, spans: &[(usize, usize)], call: &str) -> Vec<usize> {
    let whole_name = |at: usize| call.starts_with('.') || !expr[..at].ends_with(is_ident);
    expr.match_indices(call).filter(|&(at, _)| whole_name(at) && !within(spans, at)).map(|(at, m)| at + m.len()).collect()
}

/// The parts of `expr` that no warning shows: the arguments of [`UNSHOWN_ARGUMENTS`].
fn unshown_spans(expr: &str, spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let calls = UNSHOWN_ARGUMENTS.iter().flat_map(|call| calls_at(expr, spans, call));
    calls.map(|at| (at, at + top_level(&expr[at..]).1)).collect()
}

/// The values that each `format!` in `expr` writes into its text. A literal there is a part of a warning; a constant can
/// be a whole one (`format!("{}: {n}", TOO_DEEP)`).
fn written_spans(expr: &str, spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let values = |at: usize| {
        let (commas, end) = top_level(&expr[at..]);
        Some((at + commas.first()?, at + end))
    };
    calls_at(expr, spans, "format!(").into_iter().filter_map(values).collect()
}

/// The texts that a `concat!` in `expr` joins from literals, each with where the `concat!` starts and ends.
fn joined_literals(expr: &str, spans: &[(usize, usize)]) -> Vec<(usize, usize, String)> {
    let joined = expr.match_indices("concat!(").filter(|&(at, _)| !within(spans, at)).filter_map(|(at, m)| {
        let args = &expr[at + m.len()..];
        let parts: Option<String> = arguments(args).into_iter().filter(|arg| !arg.is_empty()).map(leading_text).collect();
        Some((at, at + m.len() + top_level(args).1, parts?))
    });
    joined.collect()
}

/// The catalog template of `text`, the literal between `start` and `end` of `expr`, when a warning can show it: a
/// sentence of three words or more, outside `unshown`, that is no pattern, no key and nothing that a value is compared with.
fn shown_text(expr: &str, start: usize, end: usize, text: &str, unshown: &[(usize, usize)]) -> Option<String> {
    let (before, after) = (expr[..start].trim_end(), expr[end..].trim_start());
    let is_key = before.strip_suffix('[').is_some_and(|b| b.ends_with(is_ident)) || after.starts_with(':');
    let is_pattern = after.starts_with("=>") || after.starts_with('|') || ["==", "!="].iter().any(|op| before.ends_with(op));
    if holds(unshown, start) || is_key || is_pattern || !is_sentence(text) {
        return None;
    }
    let formatted = before.ends_with("format!(") || holds_placeholder(text);
    Some(if formatted { as_template(text) } else { as_literal_key(text) })
}

/// Whether `text` is one line with three words or more besides its placeholders, and no piece that another text goes on.
fn is_sentence(text: &str) -> bool {
    let mut in_name = false;
    let outside = |c: char| {
        in_name = c == '{' || (in_name && c != '}');
        if in_name || c == '}' { ' ' } else { c }
    };
    let words: String = text.chars().map(outside).collect();
    let is_word = |word: &&str| word.contains(char::is_alphabetic);
    let is_piece = text.starts_with([' ', ',', ';', '.']) || text.ends_with([' ', '(']) || text.contains('\n');
    !is_piece && words.split_whitespace().filter(is_word).count() >= 3
}

/// Whether `text` has a name in braces, which the code replaces with a value (`many.replace("{n}", …)`).
fn holds_placeholder(text: &str) -> bool {
    text.split('{').skip(1).any(|rest| rest.split_once('}').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(is_ident)))
}

/// The English message shapes of the bundled catalogs, by language code.
pub(super) fn message_shapes() -> BTreeMap<String, BTreeSet<String>> {
    let catalog = shared();
    let mut out = BTreeMap::new();
    for (code, _, rows) in unpacked() {
        if let Some(lang) = Lang::from_code(&code) {
            out.insert(code, message_shapes_in(&catalog, lang, &rows));
        }
    }
    out
}

/// The shape of each `@msg` row and each English form of each `@msgplural` row that `catalog` read for `lang`.
fn message_shapes_in(catalog: &I18n, lang: Lang, rows: &str) -> BTreeSet<String> {
    let mut shapes = BTreeSet::new();
    for row in rows.strip_prefix('\u{feff}').unwrap_or(rows).lines() {
        let mut columns = row.split('\t');
        let (Some(context @ ("@msg" | "@msgplural")), Some(source)) = (columns.next(), columns.next()) else { continue };
        let source = unescaped(source);
        if catalog.get(lang, context, &source).is_some() {
            if context == "@msgplural" {
                shapes.extend(source.split('|').map(message_shape));
            } else {
                shapes.insert(message_shape(&source));
            }
        }
    }
    shapes
}

/// `template` with placeholder names numbered by first occurrence. Repeated names keep the same number.
/// Doubled braces keep their spelling.
pub(super) fn message_shape(template: &str) -> String {
    let mut shape = String::with_capacity(template.len());
    let mut numbers = BTreeMap::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        shape.push_str(before);
        if let Some(tail) = after.strip_prefix('{') {
            shape.push_str("{{");
            rest = tail;
        } else if let Some((name, tail)) = after.split_once('}') {
            let next = numbers.len() + 1;
            let number = numbers.entry(name).or_insert(next);
            shape.push_str(&format!("{{{number}}}"));
            rest = tail;
        } else {
            shape.push('{');
            rest = after;
        }
    }
    shape + rest
}

/// The scan reads literals, constants, conditional branches, tables held by locals, loop lists, and `concat!` calls.
/// It follows functions, helpers, fields, command reply assignments, and constants inserted into format strings.
/// It skips interface strings, comparisons, other format arguments, sentence fragments, and unrelated tables.
#[test]
fn the_warning_scan_reads_each_way_a_warning_is_made() {
    let reader = r##"
const LENSES: &str = "lens fills were left out";
const LAYERS: [(&str, &str); 1] = [("1 layer was left out", "{n} layers were left out")];
const TOO_DEEP: &str = "groups nested too deep were left out";
const CHOICES: &[Choice] = &[Choice { about: "write the file with its layers" }];
fn read(out: &mut Drawing, n: usize) {
    out.warnings.push(LENSES.into());
    out.warnings.push(if n == 1 { format!("{n} clip was cut short") } else { format!("{n} clips were cut short") });
    let notes = [(n > 2, "text paths were not read")];
    out.read_warnings.extend(notes.iter().filter(|(on, _)| *on).map(|(_, w)| w.to_string()));
    for w in ["page sizes were not read"] {
        if !out.warnings.iter().any(|w| w.contains("pages of some other size")) {
            out.warnings.push(w.into());
        }
    }
    out.warn(concat!("list numbers ", "were not read"));
    out.warnings.push(damaged(n));
    out.warnings.push(format!("{}: {n}", TOO_DEEP));
    out.warnings.push(format!("{TOO_DEEP} ({n})"));
    reply["warning"] = serde_json::json!("some objects were measured by their bounding box");
    let reply = json!({ "warning": "some shapes were clipped", "name": "a drawing of its own" });
    let reply = json!({ "warnings": ["some fills were flattened"], "name": "a drawing of its own" });
    reply.insert("warning".into(), json!("some masks were dropped"));
    reply.insert("warnings".into(), json!(["some strokes were outlined"]));
    out.log(r#"an example: "warning": "this example is not shown", "warnings".into(), "this example is not shown""#);
    let fallback = Some("the earlier view was used");
    let mut fallback = Some("the original view was kept");
    if n > 1 {
        fallback = Some("the saved view was used");
    }
    match n {
        0 => fallback = Some("the default view was used"),
        _ => out.log("the view did not change"),
    }
    other_fallback = Some("the other view was used");
    let same = fallback == Some("the compared view was used");
    out.fallback = Some("the field view was used");
    out.log(r#"fallback = Some("the logged view was used");"#);
    if let Some(why) = fallback {
        out.warnings.insert(0, why.to_string());
    }
    out.warnings.extend(old.iter().filter(|w| !w.contains("the text of an old warning")).cloned());
    out.log("no warning has this text");
    note("tiles", tl!("The tiles overlap by this much"));
}
fn preview(n: usize) -> Opened {
    let why = if n == 0 { "only the preview was read" } else { "only the first page was read" };
    Opened { warnings: vec![why.into()], name: "a drawing of its own" }
}
fn damaged(n: usize) -> String {
    let mut text = format!("page {n} is damaged: {}", if n > 1 { "it is not drawn" } else { "it is drawn in part" });
    text.push_str(", and so are others");
    text
}
fn layer_warnings(n: usize) -> Vec<String> {
    LAYERS.iter().map(|(one, many)| if n == 1 { one.to_string() } else { many.replace("{n}", &n.to_string()) }).collect()
}
fn choice_note(kind: &str) -> Option<&'static str> {
    match kind {
        "a kind with a note" => Some("this choice is not kept"),
        _ => CHOICES.first().map(|c| c.about),
    }
}
"##;
    // Another crate's constant of the same name does not replace the reader's own.
    let writer = "const LENSES: &str = \"lens fills are written flat\";\nfn write(out: &mut Drawing) { out.note(LENSES); }\n";
    let read = warnings_of(&[(0, reader.to_string())]);
    let expected = [
        "1 layer was left out",
        "groups nested too deep were left out",
        "groups nested too deep were left out ({n})",
        "groups nested too deep were left out: {n}",
        "lens fills were left out",
        "list numbers were not read",
        "only the first page was read",
        "only the preview was read",
        "page sizes were not read",
        "page {n} is damaged: {_1}",
        "some fills were flattened",
        "some masks were dropped",
        "some objects were measured by their bounding box",
        "some shapes were clipped",
        "some strokes were outlined",
        "text paths were not read",
        "the default view was used",
        "the original view was kept",
        "the saved view was used",
        "this choice is not kept",
        "{n} clip was cut short",
        "{n} clips were cut short",
        "{n} layers were left out",
    ];
    assert_eq!(read.iter().map(String::as_str).collect::<Vec<_>>(), expected);
    let both = warnings_of(&[(0, reader.to_string()), (1, writer.to_string())]);
    assert_eq!(both.difference(&read).collect::<Vec<_>>(), ["lens fills are written flat"]);
}

/// The scan reads the text given to a parameter for a warning, the text a local closure or a `note` field gives, and the
/// text of an error that a function makes. It skips a parameter of a function that only asks about a text, a function
/// that many share a name with, an error a function passes on, and text for the log.
#[test]
fn the_warning_scan_follows_warnings_through_functions() {
    let reader = r##"
const LEFT_OUT: &str = "foreign art was left out";
impl Reader {
    fn left_out(&mut self, hidden: bool, warning: &str) { self.list.add(warning) }
    fn warned(&self, warning: &str) -> bool { self.list.has(warning) }
    fn read(&mut self) -> Result<(), String> {
        self.left_out(false, LEFT_OUT);
        self.left_out(self.asks("a question is no warning"), &format!("{LEFT_OUT} ({e})"));
        let unseen = |n: usize| (n > 0).then(|| format!("{n} hidden objects were left out"));
        self.notes.extend(unseen(self.hidden));
        if self.warned("this text is only looked for") {
            log::warn!("this line is only logged");
        }
        self.sizes().map_err(|_| no_memory())?;
        let kind = Kind { note: many.then_some("the profile was not kept"), name: "a name of its own" };
        if self.deep { return Err(too_deep()); }
        self.first().ok_or_else(|| Self::empty())?;
        Err(self::parsed(2)?)
    }
    fn empty() -> String { "the file is empty inside".into() }
}
fn no_memory() -> String { log::warn!("the memory is used up"); "there is no memory for it".into() }
fn too_deep() -> String { nested_past(MAX) }
fn nested_past(max: usize) -> String { format!("groups nest deeper than {max} levels") }
fn parsed(n: usize) -> Result<String, String> { Ok("this text is no error".into()) }
"##;
    let expected = [
        "foreign art was left out",
        "foreign art was left out ({e})",
        "groups nest deeper than {max} levels",
        "the file is empty inside",
        "the profile was not kept",
        "there is no memory for it",
        "{n} hidden objects were left out",
    ];
    let read = warnings_of(&[(0, reader.to_string())]);
    assert_eq!(read.iter().map(String::as_str).collect::<Vec<_>>(), expected);

    // The parameter's function is private to its crate, and a third function of its name makes the calls uncertain.
    let caller = "fn write(r: &mut Reader) { r.left_out(true, \"the other crate wrote this\"); }".to_string();
    let elsewhere = warnings_of(&[(0, reader.to_string()), (1, caller)]);
    assert_eq!(elsewhere, read);
    let shared = "fn left_out() {}\nmod a { fn left_out() {} }".to_string();
    let uncertain = warnings_of(&[(0, reader.to_string()), (0, shared)]);
    assert_eq!(read.difference(&uncertain).collect::<Vec<_>>(), ["foreign art was left out", "foreign art was left out ({e})"]);
}

/// A call written in a literal is an example, and `write!` and `writeln!` write a file's contents: neither is a warning.
#[test]
fn the_warning_scan_skips_examples_and_written_files() {
    let source = r##"
const EXAMPLE: &str = r#"record("this is only example text")"#;
fn record(warning: &str) { LIST.add(warning) }
fn rename() { record("the swatch was renamed"); }
fn media_note(out: &mut String) -> String {
    let _ = writeln!(out, "/setpagedevice where pop setpagedevice if");
    let _ = write!(out, "{} exch sub settransfer", 1);
    "the paper size is not set".into()
}
"##;
    let read = warnings_of(&[(0, source.to_string())]);
    assert_eq!(read.iter().map(String::as_str).collect::<Vec<_>>(), ["the paper size is not set", "the swatch was renamed"]);
}

/// A constant after a type is the type's own, after `Self` one of a type, and any other one belongs to no type. One that
/// the scan does not find has no text.
#[test]
fn the_warning_scan_keeps_the_constants_of_types_apart() {
    let reader = r#"
impl<'a> Reader for LeftOut<'a> {
    const ALL: [LeftOut; 2] = [LeftOut::Art, LeftOut::Type];
    const WARNING: &'static str = "foreign art was left out";
    const AGAIN: &'static str = "foreign type was left out";
    fn read(&self, out: &mut Drawing) {
        const LOCAL: &str = "the reader read it twice";
        out.warnings.push(LOCAL.into());
        out.warnings.push(Self::AGAIN.into());
    }
}
fn read(out: &mut Drawing) {
    out.warnings.extend(LeftOut::ALL.iter().map(|l| l.text()));
    out.warnings.push(LeftOut::WARNING.into());
    out.warnings.push(limits::TOO_DEEP.into());
    out.warnings.push(format!("{}: {n}", LeftOut::WARNING));
}
"#;
    let panels = r#"
pub(crate) const ALL: [&str; 1] = ["a table of a module"];
const WARNING: &str = "the panel closed by itself";
pub const TOO_DEEP: &str = "groups nested too deep were left out";
pub trait Names {
    const AGAIN: &'static str = "a name of the trait";
}
impl View {
    pub const ALL: [&'static str; 1] = ["show a large list"];
    pub const TOO_DEEP: &'static str = "a view in a view";
}
"#;
    let expected = [
        "foreign art was left out",
        "foreign art was left out: {n}",
        "foreign type was left out",
        "groups nested too deep were left out",
        "the reader read it twice",
    ];
    let read = warnings_of(&[(0, reader.to_string()), (1, panels.to_string())]);
    assert_eq!(read.iter().map(String::as_str).collect::<Vec<_>>(), expected);
}

/// A quoted `#[test]` starts no test function, and a test function ends at its own brace.
#[test]
fn test_functions_are_left_out_of_the_scanned_code() {
    let code = "fn go() { let s = \"#[test]\"; app.status(\"the first\"); }\nfn next() { app.status(r#\"#[test] fn a() {\"#); }\n";
    assert_eq!(without_test_fns(code), code);
    let test = "#[test]\nfn a_test() { assert_eq!(made(\"}\"), \"#[test]\"); }";
    assert_eq!(without_test_fns(&format!("{code}{test}\n{code}{test}")), format!("{code}\n{code}"));
    let file = format!("{code}// #[test] in a comment\n#[should_panic]\n{test}\n#[cfg(test)]\nmod tests {{ {test} }}\nfn last() {{}}\n");
    assert_eq!(production_code(&file), format!("{code}\n#[should_panic]\n\n\nfn last() {{}}\n"));
}

/// The scan of the apps reads the statuses they set, by value, by a local, or by the function that makes them, and the
/// message given to the interface for a file that didn't open. It skips the log, test functions and other calls.
#[test]
fn the_app_scan_reads_each_way_a_status_is_set() {
    let app = r##"
const NOT_READ: &str = "The settings could not be read";
const BAD_PATH: &str = "a path that can't be opened";
fn start(app: &mut App) {
    app.status_first(format!("The renderer {summary} was used"));
    let notice = if software { format!("The slow renderer {summary} was used") } else { return };
    app.status_first(notice);
    if let Some(reset) = reset_notice(report) { app.status(reset); }
    app.ui.status = "The session did not finish".into();
    let message = report.reason.map(|why| because(why));
    report_open_error(app, &names.join(", "), BAD_PATH);
    notice(&["The browser could not start the renderer"]);
    log::warn!("this line is only logged");
    app.log("this line is not shown");
}
fn reset_notice(report: &Report) -> Option<String> {
    Some(format!("{NOT_READ}. The old file is kept as {}", name(report)))
}
fn because(why: &str) -> String { format!("The settings are not saved: {why}") }
#[test]
fn a_status_of_a_test() { app.status("this status is in a test"); }
fn stop(app: &mut App) { app.status("The window was closed first"); }
"##;
    let expected = [
        "The browser could not start the renderer",
        "The renderer {summary} was used",
        "The session did not finish",
        "The settings are not saved: {why}",
        "The settings could not be read. The old file is kept as {_1}",
        "The slow renderer {summary} was used",
        "The window was closed first",
        "a path that can't be opened",
    ];
    let shown = statuses_of(&[(0, without_test_fns(app))]);
    assert_eq!(shown.iter().map(String::as_str).collect::<Vec<_>>(), expected);
}

/// The untranslated report lists the messages of the desktop and the browser app, and the templates that the browser
/// app translates before a file's name goes in.
#[test]
fn untranslated_report_checks_the_apps() {
    let reported = reported_messages();
    for message in [
        "Couldn't cut to the clipboard: {error}",
        "Could not list clipboard publication formats",
        "Changes to the preferences are not being saved: {why}",
        "The preferences file was damaged, so it is kept as {names}",
        "The graphics processor tried first couldn't show the window, so VectorCraft started again on {summary}",
        "The printer {name} is not installed",
        "can't show {path}: {e}",
        "the spooler accepted no bytes",
        "direct PDF: cannot connect to {host}:{port}: {e}",
        "direct PDF: {host}:{port} has no addresses",
        "Missing Windows clipboard owner",
        "The graphics were lost and have been restarted",
        "A browser with WebGPU or WebGL2 is required.",
    ] {
        assert!(reported.contains(message), "the report skips {message:?}");
    }
    let template = "Couldn't read {name}: the browser didn't report its size";
    assert!(tl_literals().contains(template), "the report skips {template:?}");
}

/// The untranslated report lists the warnings of the readers, the writers and the commands.
#[test]
fn untranslated_report_checks_import_and_export_warnings() {
    let reported = reported_messages();
    let listed = [
        ("cad", "gradients are written as one colour, the average of their stops"),
        ("cut", "opacity masks are not applied: the art they mask is cut whole"),
        ("engine", vectorcraft_engine::cmd::bristle_strokes::WARNING),
        ("engine", "the CMYK profile the image embeds can't be used ({why}), so its colors were not converted"),
        ("engine", "the RGB profile the image embeds can't be used ({why}), so its colors were not converted"),
        ("engine", "the image was not given the document's RGB profile: {why}"),
        ("engine", "the linked image keeps its file's colors: {why}"),
        (
            "engine",
            concat!(
                "the linked image was converted with the rendering intent and black-point compensation of the document's color settings: ",
                "its own could not be used",
            ),
        ),
        ("engine", "the {space} profile “{named}” of the linked image is not loaded: its colors were made with the working {space} space"),
        ("eps-read", "an image VectorCraft can't read was left out"),
        ("eps-read", "art in a part of the file that VectorCraft doesn't know (`{ty}`) was left out"),
        ("eps-read", "it decompresses to more than {_1} MB"),
        ("eps-read", "it has {_1}, which VectorCraft doesn't read from it yet"),
        ("eps-read", "non-native art (a placed PDF's content) that VectorCraft can't read is left out ({e})"),
        ("eps-read", "small kana take the spacing of hiragana"),
        ("eps-read", "Could not restore the pattern appearance of a graphic style `{name}`. {detail}"),
        (
            "eps-read",
            "some type used as a mask in linked areas, wraparound text or a compound path, or outside the groups of a symbol or a pattern, doesn't clip",
        ),
        ("eps-read", "{n} text objects that the file keeps but its page doesn't draw (what is left of type turned to outlines) are left out"),
        ("eps-read", "the RGB images don't carry the document's color profile, which is too large for their number: they were converted to sRGB"),
        ("eps-read", "the file's layers weren't read ({why}): they hold the art of its page"),
        ("eps-read", "the file's layers weren't read ({why}): they hold the art of its page, and the layers its page doesn't draw come in empty"),
        ("eps-read", "the file's layers weren't read from its editing data ({why}): they come from its PDF part"),
        (
            "eps-read",
            concat!(
                "the file's layers weren't read from its editing data ({why}): they hold the art of its PDF part, ",
                "and the layers that part doesn't draw come in empty",
            ),
        ),
        ("engine", "{n} text object doesn't fit its frame: the text past the end of the frame doesn't print (id {list})"),
        ("engine", "{n} text objects don't fit their frames: the text past the end of each frame doesn't print (ids {list} and {more} more)"),
        (
            "engine",
            "{n} text objects don't fit their frames: the text past the end of each frame isn't drawn in the export (ids {list} and {more} more)",
        ),
        (
            "engine",
            concat!(
                "{n} text objects run over the edges of their artboards: ",
                "the parts past the edges aren't drawn in the export (ids {list} and {more} more)",
            ),
        ),
        ("eps-read", "hidden layers have art this can't read ({kinds}), left out of them"),
        ("engine", "in the files of artboards {names} and {n} more: {text}"),
        ("engine", "{total} font(s) could not be loaded and were left out: {names} and {n} more"),
        ("engine", "blend modes were lost in the PSD layers: art in {what}; {n} more no longer blends with the layers below it"),
        ("eps-read", "hidden layers have art this can't read ({kinds}, {n} more), left out of them"),
        ("eps-read", "art VectorCraft can't read from the file yet is left out ({kinds}, {n} more)"),
        ("eps-read", "symbols with type that wasn't made from the file's text document are left out ({names}, {n} more)"),
        ("import", "{n} adjustment layers were not applied"),
        ("import", "the profile the file embeds can't be used for its CMYK colors ({why}), so they show as those of a file without one"),
        ("import", "the profile the file embeds can't be used for its {colors} colors ({why}), so they show as those of a file without one"),
        ("metafile", "character spacing was not applied"),
        (
            "pdf",
            concat!(
                "the file paints some layers in turns: where their art overlaps, it may be stacked in another order than in the file. ",
                "The layers are {names} and {n} more",
            ),
        ),
        ("pdf", "there is no ink named {names} to print (inks: {inks})"),
        ("pdf", "there is no ink named {names} and {n} more to print (inks: {inks})"),
        ("pdf", "there is no ink named {names} to print (inks: {inks} and others)"),
        ("pdf", "there is no ink named {names} and {n} more to print (inks: {inks} and others)"),
        ("pdf", "{names} print as process inks already: only spot inks convert to process"),
        ("svg", "images linked from filters are embedded in the document: {names}"),
        ("svg", "images linked from filters are embedded in the document: {names} and {n} more"),
        ("svg", "colors that can't be read were left out: {named}"),
        ("svg", "colors that can't be read were left out: {named} and others"),
        ("svg", "a stroke scaled more in one direction than in the other came in with one width, the mean of the two: {names}"),
        ("svg", "{n} strokes scaled more in one direction than in the other came in with one width each, the mean of the two: {names}"),
        ("svg", "CSS variables without a usable value were left out: {names}"),
        ("svg", "CSS variables without a usable value were left out: {names} and others"),
        ("svg", "CSS variables set on or around a <use> don't change what it shows: {names}"),
        ("svg", "CSS variables set on or around a <use> don't change what it shows: {names} and others"),
        ("svg", "SVG holds the saved preview of a linked image whose file is missing, unreadable or changed (relink or update it)"),
        ("text-import", "the Word document's drawn shapes were left out"),
    ];
    for (krate, warning) in listed {
        assert!(warning_literals_in(&[krate]).contains(warning), "{krate}: {warning}");
        assert!(reported.contains(warning), "the report skips {krate}: {warning}");
    }
}

/// The errors of commands that shorten a list of names are in the report with a count of the rest.
#[test]
fn untranslated_report_lists_errors_that_shorten_a_list() {
    let reported = reported_messages();
    for part in [
        "give `entry` ({total} total): {names} and {n} more",
        "reading it left things out ({what}; {n} more): writing over it",
        "reading it left things out ({what}; {n} more): sending the job there",
    ] {
        assert!(reported.iter().any(|m| m.contains(part)), "{part}");
    }
}

/// A `@msgplural` row takes only a number for `{n}`, so a name that holds the text before the count stays whole.
#[test]
fn a_counted_row_keeps_names_whole_that_look_like_the_end_of_the_list() {
    let row = |start: &str, end: &str| format!("@msgplural\t{start}{end}|{start}{end}");
    let rows = [
        row("files are embedded: {names}", " and {n} more") + "\tDateien eingebettet: {names} + {n}|Dateien eingebettet: {names} + {n}",
        row("art is left out ({names}", ", {n} more)") + "\tOhne: {names} + {n}|Ohne: {names} + {n}",
    ];
    let (catalog, _) = I18n::from_owned([("de".to_string(), String::new(), rows.join("\n"))], &["de"]);
    let de = catalog.from_code("de").expect("German offered in the fixture");
    for (english, shown) in [
        ("files are embedded: Arts and Crafts.png, b.png and 2 more", "Dateien eingebettet: Arts and Crafts.png, b.png + 2"),
        ("art is left out (a, b, c, 2 more)", "Ohne: a, b, c + 2"),
    ] {
        assert_eq!(catalog.message(de, english), shown);
    }
}

/// Each accepted message and plural form counts by shape, including repeated placeholders and literal braces.
#[test]
fn message_shapes_cover_message_rows_and_plural_forms() {
    let shapes = message_shapes();
    let warnings = warning_literals_in(&["metafile"]);
    for warning in ["{n} record of kinds VectorCraft doesn't read was skipped", "{n} records of kinds VectorCraft doesn't read were skipped"] {
        assert!(warnings.contains(warning), "{warning}");
        assert!(shapes["es"].contains(&message_shape(warning)), "{warning}");
    }

    // A row without a translation shows nothing, so its forms still need one.
    let rows = "@msgplural\t{n} clip|{n} clips\t{n} Clip|{n} Clips\n\
                @msgplural\t{n} lens|{n} lenses\n\
                @msg\tMoved {name} to {name}\t{name} nach {name} verschoben\n\
                @msg\tpage was skipped: {_1}\tSeite wurde übersprungen: {_1}\n\
                @msg\tthe {{why}} marker was left out\tdie Markierung {{why}} wurde ausgelassen";
    let (catalog, _) = I18n::from_owned([("de".to_string(), String::new(), rows.to_string())], &["de"]);
    let de = catalog.from_code("de").expect("German offered in the fixture");
    let shapes = message_shapes_in(&catalog, de, rows);
    assert_eq!(
        shapes.iter().collect::<Vec<_>>(),
        ["Moved {1} to {1}", "page was skipped: {1}", "the {{why}} marker was left out", "{1} clip", "{1} clips"],
    );
    assert!(shapes.contains(&message_shape("Moved {a} to {a}")));
    let distinct = message_shape("Moved {a} to {b}");
    assert_eq!(distinct, "Moved {1} to {2}");
    assert!(!shapes.contains(&distinct));
    assert!(shapes.contains(&message_shape("page was skipped: {why}")));
    assert!(!shapes.contains(&message_shape("the {why} marker was left out")));
}
