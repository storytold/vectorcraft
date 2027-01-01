//! Which lines of a change are old code in a new place.
//!
//! A function, constant, type or macro call whose code leaves one place and appears in another is
//! moved: from one file or crate to another, within a file, or in or out of an inline module. Each
//! item of the base stands for one item of the work tree, so a copy of code that stays where it was
//! is new. An item that is still in its file, as it was or edited there, does not count as gone.
//!
//! Items are compared without indentation, blank lines, `use` declarations, the visibility at the
//! start of a line and the line breaks that rustfmt adds or takes away. An item with the same kind and
//! name that keeps at least half of its lines is moved and edited: its new and changed lines are
//! changed lines, and a line taken out changes the lines next to it.
//!
//! The methods of an `impl` or a `trait` and the items of an inline module or of a macro call like
//! `proptest! { … }` are items of their own.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{
    Lines, body_open, find, hunk_range, hunk_side, inert_deleted_line, is_ident, lines_affecting_tests, lines_in_literals, mask, mask_parts,
    matching, name_at, parallel, patch_path, skip_ws,
};

/// The most cells of the table that compares the lines of two items. The lines of larger items that
/// differ count as edited.
const MAX_CELLS: usize = 4_000_000;

/// Stands for whitespace outside literals while a source is masked.
const SPACE: char = '\u{1}';

/// Starts the key of a line whose `)` closes a tuple of one element, which its comma makes a tuple.
const ONE_TUPLE: char = '\u{2}';

/// The first and last line of a range, 1-based.
pub(super) type Range = (usize, usize);

/// The hunks of one file in a diff: the start and the line count of the old side and of the new side.
#[derive(Default)]
pub(super) struct Hunks(Vec<((usize, usize), (usize, usize))>);

impl Hunks {
    /// The hunks of each file of `diff`, by its path.
    pub(super) fn by_file(diff: &str) -> HashMap<String, Hunks> {
        let mut files: HashMap<String, Hunks> = HashMap::new();
        let (mut header, mut path) = (false, None);
        for line in diff.lines() {
            if line.starts_with("diff --git ") {
                (header, path) = (true, None);
            } else if let Some(label) = line.strip_prefix("--- ").or_else(|| line.strip_prefix("+++ ")).filter(|_| header) {
                // `/dev/null` has no prefix, and the other label names the file.
                let named = patch_path(label).and_then(|p| p.strip_prefix("a/").or_else(|| p.strip_prefix("b/")).map(str::to_owned));
                path = named.or(path);
            } else if let (Some(hunk), Some(path)) = (line.strip_prefix("@@ "), &path) {
                header = false;
                if let (Some(old), Some(new)) = (hunk_side(hunk, '-'), hunk_range(hunk)) {
                    files.entry(path.clone()).or_default().0.push((old, new));
                }
            }
        }
        files
    }

    /// The line of the old side that `line` of the new side is, or `None` for a line that the change
    /// adds.
    pub(super) fn base_line(&self, line: usize) -> Option<usize> {
        let mut old = line;
        for &((old_start, old_count), (start, count)) in &self.0 {
            // The first line after the hunk: a side without lines names the line before it.
            let (old_next, next) = (old_start + old_count.max(1), start + count.max(1));
            if line >= next {
                old = old_next + (line - next);
            } else {
                return (count == 0 || line < start).then_some(old);
            }
        }
        Some(old)
    }

    fn removes(&self, (first, last): Range) -> bool {
        self.0.iter().any(|&((start, count), _)| count > 0 && start <= last && first < start + count)
    }
}

/// The moved code of a change.
#[derive(Default)]
pub(super) struct Moves {
    /// By file and line of the work tree: the base file, as an index of `paths`, and the lines there.
    from: HashMap<String, HashMap<usize, (usize, Range)>>,
    paths: Vec<String>,
    /// By file, the lines of moved items, blank lines and imports included.
    lines: HashMap<String, BTreeSet<usize>>,
    /// By file, the lines next to one that a moved item lost.
    edited: HashMap<String, BTreeSet<usize>>,
    /// By base file, the lines of the items that moved.
    gone: HashMap<String, BTreeSet<usize>>,
}

impl Moves {
    /// The base file and its lines that `line` of `path` comes from, when it is in moved code and has
    /// not been edited.
    pub(super) fn origin(&self, path: &str, line: usize) -> Option<(&str, Range)> {
        let &(file, lines) = self.from.get(path)?.get(&line)?;
        Some((&self.paths[file], lines))
    }

    /// Whether `line` of the base file `path` is in an item that moved.
    pub(super) fn is_gone(&self, path: &str, line: usize) -> bool {
        self.gone.get(path).is_some_and(|lines| lines.contains(&line))
    }

    /// The base files that moved code comes from.
    pub(super) fn sources(&self) -> impl Iterator<Item = &String> {
        self.gone.keys()
    }

    /// `changed`, the changed lines of `path` (`None`: all of its `count` lines), without those that
    /// moved, and with the lines next to one that a moved item lost.
    pub(super) fn edited(&self, path: &str, changed: Option<&BTreeSet<usize>>, count: usize) -> Option<BTreeSet<usize>> {
        let Some(moved) = self.lines.get(path) else { return changed.cloned() };
        let mut lines: BTreeSet<usize> = match changed {
            Some(changed) => changed.difference(moved).copied().collect(),
            None => (1..=count).filter(|line| !moved.contains(line)).collect(),
        };
        lines.extend(self.edited.get(path).into_iter().flatten());
        Some(lines)
    }

    /// Finds the moved items of the files of `changed` ([`super::changed_in`]), whose hunks are in
    /// `hunks`. `read_base` and `read_work` give a file with all of its blank lines.
    pub(super) fn find(
        changed: &BTreeMap<String, Option<BTreeSet<usize>>>,
        hunks: &HashMap<String, Hunks>,
        read_base: &dyn Fn(&str) -> Option<String>,
        read_work: &dyn Fn(&str) -> Option<String>,
    ) -> Moves {
        // Nothing moved when no file lost a line.
        if !hunks.iter().any(|(path, h)| changed.contains_key(path) && h.0.iter().any(|&((_, count), _)| count > 0)) {
            return Moves::default();
        }
        let sources: Vec<(&String, Option<String>, Option<String>)> =
            changed.keys().map(|path| (path, hunks.get(path).and_then(|_| read_base(path)), read_work(path))).collect();
        let none = Hunks::default();
        let files: Vec<Changed> = parallel::map(&sources, |(path, old, new)| {
            let old = old.as_deref().map(Side::read);
            let new = new.as_deref().map(Side::read);
            let hunks = hunks.get(*path).unwrap_or(&none);
            let base_of = match (&old, &new) {
                (Some(_), Some(new)) => (1..=new.keys.len()).map(|line| hunks.base_line(line)).collect(),
                _ => vec![],
            };
            Changed { path, old, new, hunks, base_of, lines: changed[*path].as_ref() }
        });
        Pairs::of(&files).moves()
    }
}

/// A changed file at the base and in the work tree.
struct Changed<'a> {
    path: &'a str,
    old: Option<Side<'a>>,
    new: Option<Side<'a>>,
    hunks: &'a Hunks,
    /// By line of the work tree, less 1, its line at the base; empty when a side is missing.
    base_of: Vec<Option<usize>>,
    /// The changed lines, or `None` when all of them are new.
    lines: Option<&'a BTreeSet<usize>>,
}

/// One version of a file.
struct Side<'a> {
    lines: Vec<&'a str>,
    /// The text of each line that counts when items are compared.
    keys: Vec<Option<String>>,
    items: Vec<Item>,
    src: &'a str,
    /// [`lines_affecting_tests`], when a comparison needs it.
    in_tests: OnceCell<BTreeSet<usize>>,
}

/// A function, constant, type or macro call, from its attributes and the comments right above it.
struct Item {
    kind: &'static str,
    name: String,
    /// The headers of the inline modules, `impl`s, `trait`s and macro calls around it, with their `cfg`
    /// attributes and its own, all without whitespace.
    scope: String,
    first: usize,
    /// The line where the declaration starts, after the comments and the attributes.
    head: usize,
    last: usize,
    /// The keys of its lines, joined ([`joined`]).
    text: String,
}

impl<'a> Side<'a> {
    fn read(src: &'a str) -> Side<'a> {
        let m = mask(src);
        let lines: Vec<&str> = src.split('\n').collect();
        let keys = line_keys(src, &m);
        let mut items = vec![];
        Scan { src, m: &m, starts: Lines::new(src), lines: &lines }.items(0, m.len(), 0, "", &mut items);
        for item in &mut items {
            item.text = joined(&keys, item.first..=item.last).0;
        }
        Side { lines, keys, items, src, in_tests: OnceCell::new() }
    }

    fn key(&self, line: usize) -> &str {
        self.keys[line - 1].as_deref().unwrap_or_default()
    }

    /// The lines of `item` that count when it is compared.
    fn keyed(&self, item: &Item) -> Vec<usize> {
        (item.first..=item.last).filter(|line| self.keys[line - 1].is_some()).collect()
    }

    /// The `use` declarations in `item`, without whitespace and the comma before a `}`.
    fn imports(&self, item: &Item) -> String {
        let lines = (item.first..=item.last).filter(|line| self.keys[line - 1].is_none()).map(|line| self.lines[line - 1]);
        lines.flat_map(str::chars).filter(|c| !c.is_whitespace()).collect::<String>().replace(",}", "}")
    }

    fn is_comment(&self, line: usize) -> bool {
        inert_deleted_line(self.lines[line - 1])
    }

    /// Whether taking `line` of the base out can change a finding.
    fn matters(&self, line: usize) -> bool {
        !self.is_comment(line) || self.in_tests.get_or_init(|| lines_affecting_tests(self.src)).contains(&line)
    }
}

/// The text of each line of `src`, whose [`mask`] is `m`, without the whitespace outside literals and
/// without the visibility at its start. `None` for a blank line and for the lines of a `use`. A line
/// that starts in a literal starts with a line break here, and one with a comment ends with one. A
/// line that closes a tuple of one element starts with [`ONE_TUPLE`].
fn line_keys(src: &str, m: &[u8]) -> Vec<Option<String>> {
    let is_space = |c: u8| matches!(c, b' ' | b'\t' | b'\r');
    let marked: String = src.chars().map(|c| if matches!(c, ' ' | '\t' | '\r') { SPACE } else { c }).collect();
    let literals = mask_parts(&marked, false, true);
    let in_literal = lines_in_literals(src);
    let tuples = one_tuples(m);
    let (mut at, mut in_use) = (0, false);
    let mut keys = vec![];
    for (n, line) in src.split('\n').enumerate() {
        let (start, end) = (at, at + line.len());
        at = end + 1;
        let literal = in_literal.contains(&(n + 1));
        let from = if literal { start } else { start + item_start(line) };
        if !literal && (in_use || m[from..end].starts_with(b"use ")) {
            in_use = !m[from..end].contains(&b';');
            keys.push(None);
            continue;
        }
        let mut key: Vec<u8> = if literal { vec![b'\n'] } else { vec![] };
        if !literal && tuples.contains(&from) {
            key.push(ONE_TUPLE as u8);
        }
        let (mut comment, mut gap) = (false, false);
        for i in from..end {
            let c = src.as_bytes()[i];
            if is_space(c) && literals[i] != b' ' {
                gap = true;
            } else {
                if gap && key.last().is_some_and(|&before| would_merge(before, c)) {
                    key.push(b' ');
                }
                gap = false;
                key.push(c);
            }
            comment |= !is_space(c) && m[i] == b' ' && literals[i] != b' ';
        }
        if comment {
            key.push(b'\n');
        }
        keys.push((!key.is_empty()).then(|| String::from_utf8_lossy(&key).into_owned()));
    }
    keys
}

/// Where the `)` of each tuple of one element is in the masked code `m`: `(a,)`, not the arguments of
/// a call or the parameters of a function.
fn one_tuples(m: &[u8]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    // The open brackets: which one, whether it can start a tuple, and the commas right inside it.
    let mut open: Vec<(u8, bool, usize)> = vec![];
    // The last byte before `at` that is no whitespace.
    let mut last: Option<usize> = None;
    // The end of a closure's parameters.
    let mut skip = 0;
    for (at, &c) in m.iter().enumerate() {
        match c {
            _ if at < skip => {}
            b'(' => open.push((c, last.is_none_or(|last| starts_group(m, last)), 0)),
            b'[' | b'{' => open.push((c, false, 0)),
            // Generic arguments: rustfmt puts a space before the operators `<` and `<<`.
            b'<' if open.last().is_some_and(|top| top.0 == b'<') || at > 0 && (is_ident(m[at - 1]) || m[at - 1] == b':') => {
                open.push((c, false, 0));
            }
            b'>' if last.is_some_and(|last| !matches!(m[last], b'-' | b'=')) => {
                open.pop_if(|top| top.0 == b'<');
            }
            b'|' if last.is_some_and(|last| b"(,=[{;".contains(&m[last]) || word_before(m, last) == b"move") => {
                skip = find(m, b"|", at + 1).map_or(at, |end| end + 1);
            }
            b')' | b']' | b'}' => {
                while open.pop_if(|top| top.0 == b'<').is_some() {}
                if open.pop() == Some((b'(', true, 1)) && last.is_some_and(|last| m[last] == b',') {
                    out.insert(at);
                }
            }
            b',' => {
                if let Some((_, _, commas)) = open.last_mut() {
                    *commas += 1;
                }
            }
            _ => {}
        }
        if !c.is_ascii_whitespace() {
            last = Some(at);
        }
    }
    out
}

/// Whether a `(` after the token that ends at `last` groups or starts a tuple instead of holding
/// arguments or parameters.
fn starts_group(m: &[u8], last: usize) -> bool {
    match m[last] {
        // The end of `->` or `=>`, or of generic arguments.
        b'>' => last > 0 && matches!(m[last - 1], b'-' | b'='),
        b')' | b']' | b'}' | b'!' | b'?' => false,
        c if is_ident(c) || c >= 0x80 => {
            let word = word_before(m, last);
            // A label or a lifetime: `break 'done (a,)`, `&'a (A,)`.
            m[..last + 1 - word.len()].ends_with(b"'")
                || [&b"let"[..], b"for", b"in", b"if", b"while", b"match", b"return", b"break", b"as", b"where", b"mut"].contains(&word)
        }
        _ => true,
    }
}

/// The word that ends at `last`, with the `#` of a raw identifier such as `r#match`; empty when none
/// ends there.
fn word_before(m: &[u8], last: usize) -> &[u8] {
    let start = m[..=last].iter().rposition(|&c| !is_ident(c) && c < 0x80 && c != b'#').map_or(0, |at| at + 1);
    &m[start..=last]
}

/// Whether two tokens, the first with `before` as its last byte and the second with `after` as its
/// first, can read as one without the whitespace between them: `n as` or `& &`.
fn would_merge(before: u8, after: u8) -> bool {
    let is_word = |c: u8| is_ident(c) || c >= 0x80;
    let is_operator = match after {
        b'=' => b"=!<>+-*/%^&|".contains(&before),
        // Two `>` apart only close generic arguments.
        b'>' => b"-=".contains(&before),
        b'*' => before == b'/',
        b'&' | b'|' | b'<' | b'.' | b':' | b'/' => before == after,
        _ => false,
    };
    is_operator || (is_word(before) && is_word(after))
}

/// Where the text of `line` starts after its indentation and a `pub` or `pub(…)`.
fn item_start(line: &str) -> usize {
    let text = line.trim_start();
    let visible = text.strip_prefix("pub").and_then(|rest| match rest.strip_prefix('(') {
        Some(scope) if ["crate", "super", "self", "in "].iter().any(|s| scope.starts_with(s)) => scope.split_once(')').map(|(_, rest)| rest),
        Some(_) => None,
        None => Some(rest),
    });
    let text = visible.filter(|rest| rest.starts_with(char::is_whitespace)).map_or(text, str::trim_start);
    line.len() - text.len()
}

/// The keys of `lines` as one text, with where each line starts in it. rustfmt ends a list that it
/// breaks into lines with a comma, which is left out, except in a tuple of one element.
fn joined(keys: &[Option<String>], lines: impl IntoIterator<Item = usize>) -> (String, Vec<(usize, usize)>) {
    let (mut text, mut starts) = (String::new(), vec![]);
    for line in lines {
        let Some(key) = &keys[line - 1] else { continue };
        if text.ends_with(',') && key.starts_with([')', ']', '}']) {
            text.pop();
        }
        let key = key.strip_prefix(ONE_TUPLE).unwrap_or(key);
        if text.bytes().last().zip(key.bytes().next()).is_some_and(|(before, after)| would_merge(before, after)) {
            text.push(' ');
        }
        starts.push((text.len(), line));
        text += key;
    }
    (text, starts)
}

// ---- The items of a file ----

struct Scan<'a> {
    src: &'a str,
    /// [`mask`] of `src`.
    m: &'a [u8],
    starts: Lines,
    lines: &'a [&'a str],
}

/// What a declaration is, up to its last byte, with the braces of its body.
pub(super) struct Declared {
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) end: usize,
    pub(super) body: Option<(usize, usize)>,
}

impl Scan<'_> {
    /// Adds the items between `from` and `to`, which start below line `above` and are in `scope`.
    fn items(&self, from: usize, to: usize, mut above: usize, scope: &str, out: &mut Vec<Item>) {
        let m = self.m;
        let mut at = skip_ws(m, from);
        while at < to {
            let start = at;
            let mut head = at;
            while let Some(end) = attribute_end(m, head) {
                head = skip_ws(m, end + 1);
                if m[start..].starts_with(b"#!") {
                    break;
                }
            }
            if m[start..].starts_with(b"#!") && head > start {
                at = head;
                continue;
            }
            let Some(found) = declared(m, head).filter(|d| d.end < to) else {
                at = skip_ws(m, name_at(m, head).1.max(head + 1));
                continue;
            };
            let (first, last) = (self.starts.of(start), self.starts.of(found.end));
            let mut inner = vec![];
            if let Some((open, close)) = found.body.filter(|_| matches!(found.kind, "mod" | "impl" | "trait" | "macro")) {
                let header = String::from_utf8_lossy(&m[head..open]);
                let mut scope = format!("{scope}{}", self.gates(start, head));
                scope.extend(header[item_start(&header)..].chars().filter(|c| !c.is_whitespace()).chain(['{']));
                self.items(open + 1, close, self.starts.of(open), &scope, &mut inner);
            }
            let whole = match found.kind {
                "use" | "mod" | "impl" | "trait" => false,
                "macro" => !inner.iter().any(|item| item.kind == "fn"),
                _ => true,
            };
            if whole {
                let is_note = |line: usize| {
                    let text = self.lines[line - 1].trim_start();
                    text.starts_with("//") && !text.starts_with("//!")
                };
                let notes = (above + 1..first).rev().take_while(|&line| is_note(line)).count();
                let (scope, text) = (format!("{scope}{}", self.gates(start, head)), String::new());
                let head = self.starts.of(head);
                out.push(Item { kind: found.kind, name: found.name, scope, first: first - notes, head, last, text });
            } else {
                out.append(&mut inner);
            }
            above = last;
            at = skip_ws(m, found.end + 1);
        }
    }

    /// The `cfg` and `cfg_attr` attributes from `at` to `head`, without their whitespace.
    fn gates(&self, mut at: usize, head: usize) -> String {
        let mut out = String::new();
        while let Some(end) = attribute_end(self.m, at).filter(|&end| end < head) {
            let text: String = self.src[at..=end].chars().filter(|c| !c.is_whitespace()).collect();
            if text.starts_with("#[cfg(") || text.starts_with("#[cfg_attr(") {
                out += &text;
            }
            at = skip_ws(self.m, end + 1);
        }
        out
    }
}

/// The `]` of the attribute that starts at `at`.
pub(super) fn attribute_end(m: &[u8], at: usize) -> Option<usize> {
    let rest = m.get(at..)?.strip_prefix(b"#")?;
    let inner = usize::from(rest.starts_with(b"!"));
    let open = skip_ws(m, at + 1 + inner);
    (m.get(open) == Some(&b'[')).then(|| matching(m, open)).flatten()
}

/// The declaration or macro call at `at` of masked code, after its attributes. The name of a raw identifier such
/// as `r#type` keeps its `r#`.
pub(super) fn declared(m: &[u8], mut at: usize) -> Option<Declared> {
    let name_from = |at: usize| {
        let (start, mut end) = name_at(m, at);
        if &m[start..end] == b"r" && m.get(end) == Some(&b'#') {
            end = name_at(m, end + 1).1;
        }
        (String::from_utf8_lossy(&m[start..end]).into_owned(), end)
    };
    loop {
        let (start, end) = name_at(m, at);
        let after = skip_ws(m, end);
        let next = m.get(after);
        let (name, name_end) = name_from(end);
        match &m[start..end] {
            b"" => return None,
            b"pub" => at = if next == Some(&b'(') { matching(m, after)? + 1 } else { end },
            b"unsafe" | b"async" | b"default" | b"safe" if next != Some(&b'!') => at = end,
            b"extern" => {
                // The ABI, a literal whose text is masked.
                at = if next == Some(&b'"') { find(m, b"\"", after + 1)? + 1 } else { end };
                if m.get(skip_ws(m, at)) == Some(&b'{') {
                    return block(m, "extern", String::new(), at);
                }
            }
            b"const" if matches!(name.as_str(), "fn" | "unsafe" | "async" | "extern") => at = end,
            b"const" => return statement(m, "const", name, name_end),
            b"static" if name == "mut" => {
                let (name, name_end) = name_from(name_end);
                return statement(m, "static", name, name_end);
            }
            b"static" => return statement(m, "static", name, name_end),
            b"type" => return statement(m, "type", name, name_end),
            b"use" => return statement(m, "use", String::new(), end),
            // `extern crate name;`, and not the path of a macro call such as `crate::make! { … }`.
            b"crate" if !m[after..].starts_with(b"::") => return statement(m, "use", String::new(), end),
            b"fn" => return block(m, "fn", name, name_end),
            b"struct" => return block(m, "struct", name, name_end),
            b"enum" => return block(m, "enum", name, name_end),
            b"union" if !name.is_empty() => return block(m, "union", name, name_end),
            b"trait" => return block(m, "trait", name, name_end),
            b"mod" => return block(m, "mod", name, name_end),
            b"impl" => return block(m, "impl", String::new(), end),
            b"macro_rules" if next == Some(&b'!') => {
                let (name, name_end) = name_from(after + 1);
                return call(m, "macro_rules", name, name_end);
            }
            _ => {
                let mut path_end = end;
                while m[skip_ws(m, path_end)..].starts_with(b"::") {
                    path_end = name_at(m, skip_ws(m, path_end) + 2).1;
                }
                let bang = skip_ws(m, path_end);
                let path = String::from_utf8_lossy(&m[start..path_end]).into_owned();
                return if m.get(bang) == Some(&b'!') { call(m, "macro", path, bang + 1) } else { None };
            }
        }
    }
}

/// A declaration that a body or a `;` ends.
fn block(m: &[u8], kind: &'static str, name: String, from: usize) -> Option<Declared> {
    let Some(open) = body_open(m, from) else { return statement(m, kind, name, from) };
    let close = matching(m, open)?;
    Some(Declared { kind, name, end: close, body: Some((open, close)) })
}

/// A declaration up to its `;`.
fn statement(m: &[u8], kind: &'static str, name: String, from: usize) -> Option<Declared> {
    let mut at = from;
    loop {
        match m.get(at)? {
            b'(' | b'[' | b'{' => at = matching(m, at)?,
            b';' => return Some(Declared { kind, name, end: at, body: None }),
            _ => {}
        }
        at += 1;
    }
}

/// A macro call whose arguments start at `from`.
fn call(m: &[u8], kind: &'static str, name: String, from: usize) -> Option<Declared> {
    let open = skip_ws(m, from);
    let close = matching(m, open)?;
    if m[open] == b'{' {
        return Some(Declared { kind, name, end: close, body: Some((open, close)) });
    }
    let after = skip_ws(m, close + 1);
    Some(Declared { kind, name, end: if m.get(after) == Some(&b';') { after } else { close }, body: None })
}

// ---- Which item is which ----

/// An item, as the index of its file and its index there.
type Place = (usize, usize);

/// Items of the base with the item of the work tree that each one is now.
struct Pairs<'a> {
    files: &'a [Changed<'a>],
    old: Vec<(Place, &'a Item)>,
    new: Vec<(Place, &'a Item)>,
    old_used: Vec<bool>,
    new_used: Vec<bool>,
    /// Pairs of indexes into `old` and `new`.
    found: Vec<(usize, usize)>,
}

impl<'a> Pairs<'a> {
    fn of(files: &'a [Changed<'a>]) -> Pairs<'a> {
        let places = |side: fn(&'a Changed<'a>) -> Option<&'a Side<'a>>| -> Vec<(Place, &'a Item)> {
            let items = files.iter().enumerate().filter_map(|(f, file)| Some((f, side(file)?)));
            items.flat_map(|(f, side)| side.items.iter().enumerate().map(move |(i, item)| ((f, i), item))).collect()
        };
        let (old, new) = (places(|f| f.old.as_ref()), places(|f| f.new.as_ref()));
        let (old_used, new_used) = (vec![false; old.len()], vec![false; new.len()]);
        let mut pairs = Pairs { files, old, new, old_used, new_used, found: vec![] };
        // An item that is still in its place, as it was or edited, is not free to stand for a copy.
        let stayed = pairs.matched(|(f, _), item| (f, "", "", item.text.as_str()), |old, new| pairs.keeps_head(old, new).then_some(0));
        pairs.take(stayed, true);
        let edited = pairs.matched(
            |(f, _), item| (f, item.kind, item.name.as_str(), ""),
            |old, new| {
                let (kept, (before, after)) = (pairs.kept_lines(old, new), pairs.sizes(old, new));
                (pairs.keeps_head(old, new) || kept > 0 && kept * 2 >= before.min(after)).then_some(kept)
            },
        );
        pairs.take(edited, false);
        let shifted = pairs.matched(|(f, _), item| (f, "", "", item.text.as_str()), |old, new| Some(pairs.kept_lines(old, new)));
        pairs.take(shifted, true);
        // The rest has left its place, and only code that the change adds can be the same item.
        for (used, ((f, _), item)) in pairs.old_used.iter_mut().zip(&pairs.old) {
            *used |= !files[*f].hunks.removes((item.first, item.last));
        }
        for (used, ((f, _), item)) in pairs.new_used.iter_mut().zip(&pairs.new) {
            *used |= files[*f].lines.is_some_and(|lines| lines.range(item.first..=item.last).next().is_none());
        }
        let within = pairs.matched(|(f, _), item| (f, item.kind, item.name.as_str(), ""), |old, new| pairs.alike(old, new));
        pairs.take(within, true);
        // An item whose declaration changed too, such as its visibility, is still in its module. A macro
        // call has no name of its own.
        let rewritten = pairs.matched(
            |(f, _), item| (f, item.kind, item.name.as_str(), item.scope.as_str()),
            |old, new| (!matches!(pairs.old[old].1.kind, "macro" | "extern")).then(|| pairs.kept_lines(old, new)),
        );
        pairs.take(rewritten, false);
        let exact = pairs.matched(|_, item| (0, "", "", item.text.as_str()), |_, _| Some(0));
        pairs.take(exact, true);
        let alike = pairs.matched(|_, item| (0, item.kind, item.name.as_str(), ""), |old, new| pairs.alike(old, new));
        pairs.take(alike, true);
        pairs
    }

    /// The pairs of free items with the same `key`, one old item to one new item, the highest `score`
    /// first.
    fn matched<'k>(
        &self,
        key: impl Fn(Place, &'a Item) -> (usize, &'k str, &'k str, &'k str),
        score: impl Fn(usize, usize) -> Option<usize>,
    ) -> Vec<(usize, usize)>
    where
        'a: 'k,
    {
        let mut by_key: HashMap<_, Vec<usize>> = HashMap::new();
        for (o, &(place, item)) in self.old.iter().enumerate().filter(|&(o, _)| !self.old_used[o]) {
            by_key.entry(key(place, item)).or_default().push(o);
        }
        let mut scored = vec![];
        for (n, &(place, item)) in self.new.iter().enumerate().filter(|&(n, _)| !self.new_used[n]) {
            let candidates = by_key.get(&key(place, item)).into_iter().flatten();
            scored.extend(candidates.filter_map(|&o| Some((std::cmp::Reverse(score(o, n)?), n, o))));
        }
        scored.sort_unstable();
        let (mut old, mut new) = (BTreeSet::new(), BTreeSet::new());
        let mut out = vec![];
        for (_, n, o) in scored {
            if !old.contains(&o) && !new.contains(&n) {
                old.insert(o);
                new.insert(n);
                out.push((o, n));
            }
        }
        out
    }

    /// Marks the items of `pairs` as used, and keeps the pairs whose lines are to be compared.
    fn take(&mut self, pairs: Vec<(usize, usize)>, compare: bool) {
        for &(o, n) in &pairs {
            (self.old_used[o], self.new_used[n]) = (true, true);
        }
        if compare {
            self.found.extend(pairs);
        }
    }

    fn sides(&self, old: usize, new: usize) -> Option<(&'a Side<'a>, &'a Side<'a>)> {
        let ((of, _), (nf, _)) = (self.old[old].0, self.new[new].0);
        Some((self.files[of].old.as_ref()?, self.files[nf].new.as_ref()?))
    }

    /// How many lines of the two items count.
    fn sizes(&self, old: usize, new: usize) -> (usize, usize) {
        self.sides(old, new).map_or((0, 0), |(before, after)| (before.keyed(self.old[old].1).len(), after.keyed(self.new[new].1).len()))
    }

    /// How many lines of the new item the diff shows as unchanged lines of the old one, both in one
    /// file.
    fn kept_lines(&self, old: usize, new: usize) -> usize {
        let (((f, _), before), (_, after)) = (self.old[old], self.new[new]);
        let file = &self.files[f];
        let kept = |line: &usize| {
            let keyed = file.new.as_ref().is_some_and(|side| side.keys[line - 1].is_some());
            keyed && file.base_of.get(line - 1).copied().flatten().is_some_and(|base| (before.first..=before.last).contains(&base))
        };
        (after.first..=after.last).filter(kept).count()
    }

    /// Whether the diff shows the line that declares the new item as that of the old one, both in one
    /// file. The item is then in its place, however much of its body is new.
    fn keeps_head(&self, old: usize, new: usize) -> bool {
        let (((f, _), before), (_, after)) = (self.old[old], self.new[new]);
        self.files[f].base_of.get(after.head - 1).copied().flatten() == Some(before.head)
    }

    /// How many lines with a name or a number the two items share, in any order, when that is at least
    /// half of the lines of each.
    fn alike(&self, old: usize, new: usize) -> Option<usize> {
        let (before, after) = self.sides(old, new)?;
        let words = |side: &'a Side<'a>, item: &Item| -> Vec<&'a str> {
            side.keyed(item).into_iter().map(|line| side.key(line)).filter(|key| key.contains(char::is_alphanumeric)).collect()
        };
        let (before, after) = (words(before, self.old[old].1), words(after, self.new[new].1));
        let mut left: HashMap<&str, usize> = HashMap::new();
        for key in &before {
            *left.entry(key).or_default() += 1;
        }
        let shared = after
            .iter()
            .filter(|key| {
                left.get_mut(**key).is_some_and(|count| {
                    let some = *count > 0;
                    *count = count.saturating_sub(1);
                    some
                })
            })
            .count();
        (shared > 0 && shared * 2 >= before.len().max(after.len())).then_some(shared)
    }

    fn moves(&self) -> Moves {
        let files = self.files;
        let mut moves = Moves { paths: files.iter().map(|f| f.path.to_owned()).collect(), ..Moves::default() };
        for &(o, n) in &self.found {
            let (((of, _), before), ((nf, _), after)) = (self.old[o], self.new[n]);
            let (from, to) = (&files[of], &files[nf]);
            let is_changed = to.lines.is_none_or(|lines| lines.range(after.first..=after.last).next().is_some());
            // An item that no line of the diff touches.
            if !is_changed && !from.hunks.removes((before.first, before.last)) {
                continue;
            }
            let Some((old_side, new_side)) = self.sides(o, n) else { continue };
            // Another import can change what an item that stayed in its module does.
            let in_place = of == nf && (self.keeps_head(o, n) || (&before.name, &before.scope) == (&after.name, &after.scope));
            if in_place && old_side.imports(before) != new_side.imports(after) {
                continue;
            }
            let compared = compare(old_side, before, new_side, after);
            moves.gone.entry(from.path.to_owned()).or_default().extend(before.first..=before.last);
            moves.from.entry(to.path.to_owned()).or_default().extend(compared.same.iter().map(|&(line, lines)| (line, (of, lines))));
            let blank = (after.first..=after.last).filter(|line| new_side.keys[line - 1].is_none());
            moves.lines.entry(to.path.to_owned()).or_default().extend(compared.same.iter().map(|&(line, _)| line).chain(blank));
            moves.edited.entry(to.path.to_owned()).or_default().extend(compared.edited);
        }
        // An edited line comes from no line of the base.
        for (path, edited) in &moves.edited {
            if let Some(from) = moves.from.get_mut(path) {
                from.retain(|line, _| !edited.contains(line));
            }
        }
        moves
    }
}

// ---- The lines of a moved item ----

/// The lines of a moved item that it had at the base, each with its lines there, and the unchanged
/// lines next to one that it lost.
#[derive(Default)]
struct Compared {
    same: Vec<(usize, Range)>,
    edited: Vec<usize>,
}

fn compare(before: &Side, old: &Item, after: &Side, new: &Item) -> Compared {
    let (a, b) = (before.keyed(old), after.keyed(new));
    if old.text == new.text {
        // The same code: a line such as `);` that both have can end different calls.
        let mut out = Compared::default();
        out.gap(before, &a, after, (&[], &b, &[]));
        return out;
    }
    let (old_keys, new_keys): (Vec<&str>, Vec<&str>) = (a.iter().map(|&l| before.key(l)).collect(), b.iter().map(|&l| after.key(l)).collect());
    let mut out = Compared::default();
    let (mut i, mut j) = (0, 0);
    for (x, y) in common(&old_keys, &new_keys).into_iter().chain([(a.len(), b.len())]) {
        out.gap(before, &a[i..x], after, (&b[..j], &b[j..y], &b[y..]));
        if let (Some(&line), Some(&now)) = (a.get(x), b.get(y)) {
            out.same.push((now, (line, line)));
        }
        (i, j) = (x + 1, y + 1);
    }
    out
}

impl Compared {
    /// Compares `gone`, the lines of the base between two lines that both items have, with `added`,
    /// those of the work tree, which has the lines `above` and `below` around them.
    fn gap(&mut self, before: &Side, gone: &[usize], after: &Side, (above, added, below): (&[usize], &[usize], &[usize])) {
        if gone.is_empty() {
            return;
        }
        if !added.is_empty() {
            let (old, old_starts) = joined(&before.keys, gone.iter().copied());
            let (new, new_starts) = joined(&after.keys, added.iter().copied());
            if old == new {
                // The same code with other line breaks.
                let line_at = |at: usize| old_starts[old_starts.partition_point(|&(start, _)| start <= at).max(1) - 1].1;
                for (k, &(start, line)) in new_starts.iter().enumerate() {
                    let end = new_starts.get(k + 1).map_or(new.len(), |next| next.0).saturating_sub(1).max(start);
                    self.same.push((line, (line_at(start), line_at(end))));
                }
                return;
            }
        }
        // As for a deletion in place: a comment outside tests does not count, and the comment that
        // explained a line can stand above others.
        let only_comments = gone.iter().all(|&line| before.is_comment(line));
        if !gone.iter().any(|&line| before.matters(line)) || !(added.is_empty() || only_comments) {
            return;
        }
        if added.is_empty() {
            self.edited.extend(above.last());
        }
        let is_note = |line: usize| after.lines[line - 1].trim_start().starts_with("//");
        let code = below.iter().position(|&line| !is_note(line)).map_or(below.len(), |at| at + 1);
        self.edited.extend(&below[..code]);
    }
}

/// The longest list of pairs of equal lines in the order of both texts, as indexes into `a` and `b`.
fn common(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a_rest, b_rest) = (&a[start..], &b[start..]);
    let end = a_rest.iter().rev().zip(b_rest.iter().rev()).take_while(|(x, y)| x == y).count();
    let (n, m) = (a_rest.len() - end, b_rest.len() - end);
    let mut out: Vec<(usize, usize)> = (0..start).map(|i| (i, i)).collect();
    if n * m <= MAX_CELLS {
        // The length of the longest list from each pair of lines on.
        let mut table = vec![0u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                table[at(i, j)] = if a_rest[i] == b_rest[j] { table[at(i + 1, j + 1)] + 1 } else { table[at(i + 1, j)].max(table[at(i, j + 1)]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a_rest[i] == b_rest[j] {
                out.push((start + i, start + j));
                (i, j) = (i + 1, j + 1);
            } else if table[at(i + 1, j)] >= table[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    out.extend((0..end).map(|k| (a.len() - end + k, b.len() - end + k)));
    out
}

#[cfg(test)]
mod tests {
    use super::super::{git, hits_since, is_scanned};
    use super::*;

    const A: &str = "crates/a/src/tests.rs";
    const B: &str = "crates/b/src/tests.rs";

    /// A test with one hit, `sleep` on its fourth line.
    const WAITS: &str = "#[test]\nfn waits() {\n    let n = start();\n    thread::sleep(D);\n    assert_eq!(n.count(), 1);\n}\n";
    const OTHER: &str = "fn other() -> u8 {\n    let one = 1;\n    one + 1\n}\n";

    /// The hits that count when the files of `base` change to those of `work`.
    fn since(base: &[(&str, &str)], work: &[(&str, &str)]) -> Vec<(String, usize, &'static str)> {
        let repo = tempfile::Builder::new().prefix("test-lint-moved-").tempdir().unwrap();
        let root = repo.path();
        let write = |files: &[(&str, &str)]| {
            for (path, src) in files {
                std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                std::fs::write(root.join(path), src).unwrap();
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
        git(root, &["add", "-A"]).unwrap();
        let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|p| is_scanned(p)).collect();
        let found = hits_since(root, &tree, &files, Default::default(), &Default::default()).unwrap();
        found.counted.into_iter().map(|h| (h.path, h.line, h.rule.id())).collect()
    }

    fn sleep(path: &str, line: usize) -> (String, usize, &'static str) {
        (path.to_owned(), line, "sleep")
    }

    #[test]
    fn a_hit_in_code_that_only_moved_does_not_count() {
        assert_eq!(since(&[(A, OTHER)], &[(A, OTHER), (B, WAITS)]), [sleep(B, 4)], "a new test");
        assert_eq!(since(&[(A, WAITS)], &[(B, WAITS)]), [], "to another crate");
        let (before, after) = (format!("{OTHER}\n{WAITS}"), format!("{WAITS}\n{OTHER}"));
        assert_eq!(since(&[(A, &before)], &[(A, &after)]), [], "within a file");
        let inline = format!("#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    {}\n}}\n", WAITS.trim_end().replace('\n', "\n    "));
        let file = format!("use crate::*;\n\n{}", WAITS.replace("fn waits", "pub(crate) fn waits"));
        let (lib, tests) = ("crates/a/src/lib.rs", "#[cfg(test)]\nmod tests;\n");
        assert_eq!(since(&[(lib, &inline)], &[(lib, tests), (A, &file)]), [], "out of an inline module");
        assert_eq!(since(&[(lib, tests), (A, &file)], &[(lib, &inline)]), [], "into an inline module");
    }

    #[test]
    fn a_copied_file_and_a_thread_start_that_moved_do_not_count() {
        let (a, b) = ("crates/a/src/open.rs", "crates/b/src/open.rs");
        for (src, rule) in [
            ("fn keep(bytes: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(bytes.to_vec())\n}\n", "copied-file"),
            ("fn start() {\n    std::thread::spawn(read);\n}\n", "thread-spawn"),
        ] {
            assert_eq!(since(&[(a, OTHER)], &[(a, OTHER), (b, src)]), [(b.to_owned(), 2, rule)], "new code");
            // The hit is in another column there.
            let inner = format!("mod inner {{\n    {}\n}}\n", src.trim_end().replace('\n', "\n    "));
            assert_eq!(since(&[(a, src)], &[(b, &inner)]), [], "{rule} into an inline module of another crate");
        }
    }

    /// `dropped-reply` reads the function that starts the work in another crate, which the change leaves alone.
    #[test]
    fn a_lost_reply_counts_where_it_is_new_and_not_where_it_moved() {
        let start = ("crates/ui-egui/src/placing.rs", "pub fn spawn(app: &mut App) -> Value {\n    json!({ \"background\": true })\n}\n");
        let (a, b) = ("crates/ui-dialogs/src/links.rs", "crates/ui-dialogs/src/rows.rs");
        let lost = "fn run(app: &mut App) -> Value {\n    let _ = placing::spawn(app);\n    Value::Null\n}\n";
        let found = |base: &[(&str, &str)], work: &[(&str, &str)]| {
            let (base, work) = ([&[start], base].concat(), [&[start], work].concat());
            since(&base, &work).into_iter().filter(|(.., rule)| *rule == "dropped-reply").map(|(path, line, _)| (path, line)).collect::<Vec<_>>()
        };
        assert_eq!(found(&[(a, OTHER)], &[(a, OTHER), (b, lost)]), [(b.to_owned(), 2)], "new code");
        assert_eq!(found(&[(a, lost)], &[(a, &format!("{lost}\n{OTHER}"))]), [], "on a line that did not change");
        assert_eq!(found(&[(a, lost)], &[(b, lost)]), [], "to another file");
    }

    #[test]
    fn a_plug_in_test_that_moved_counts_only_when_it_gets_less_time() {
        let test = "#[test]\nfn t() {\n    assert_eq!(load(json!({\"kind\": \"tool\"})), 1);\n}\n";
        let first = test.replace("fn t()", "fn first()");
        let both = format!("{first}\n{test}");
        let (short, steady) = (
            "[dependencies]\nvectorcraft-plugins = { workspace = true }\n",
            "[dev-dependencies]\nvectorcraft-plugins = { workspace = true, features = [\"test-steady\"] }\n",
        );
        let (a, b) = ("crates/a/Cargo.toml", "crates/b/Cargo.toml");
        assert_eq!(since(&[(a, short), (b, short), (A, test)], &[(a, short), (b, short), (B, test)]), [], "both crates give little time");
        // The hit of the file was at the test that stays.
        assert_eq!(since(&[(a, short), (b, short), (A, &both)], &[(a, short), (b, short), (A, &first), (B, test)]), [], "the second test of a file");
        let counted = since(&[(a, steady), (b, short), (A, test)], &[(a, steady), (b, short), (B, test)]);
        assert_eq!(counted, [(B.to_owned(), 3, "plugin-time")], "out of a crate that gives more time");
    }

    #[test]
    fn a_copy_counts() {
        assert_eq!(since(&[(A, WAITS)], &[(A, WAITS), (B, WAITS)]), [sleep(B, 4)], "the code stays where it was");
        let edited = WAITS.replace("n.count(), 1", "n.count(), 2");
        assert_eq!(since(&[(A, WAITS)], &[(A, &edited), (B, WAITS)]), [sleep(B, 4)], "the code stays and is edited");
        let rewritten = "#[test]\nfn waits() {\n    let mut list = read();\n    list.sort();\n    list.dedup();\n    assert_eq!(list, [1, 2]);\n}\n";
        // Only three of the nine lines are kept.
        let long = WAITS.replace("    let n = start();\n", "    let n = start();\n    n.add(1);\n    n.add(2);\n    n.add(3);\n");
        assert_eq!(since(&[(A, &long)], &[(A, rewritten), (B, &long)]), [sleep(B, 7)], "the code stays with another body");
        let visible = rewritten.replace("fn waits()", "pub(crate) fn waits()");
        assert_eq!(since(&[(A, WAITS)], &[(A, &visible), (B, WAITS)]), [sleep(B, 4)], "the code stays with another visibility and body");
        let other = rewritten.replace("fn waits()", "async fn waits()");
        assert_eq!(since(&[(A, WAITS)], &[(A, &other), (B, WAITS)]), [sleep(B, 4)], "the code stays with another declaration and body");
        let module = |name: &str, inner: &str| format!("mod {name} {{\n    use super::*;\n\n    {}\n}}\n", inner.trim_end().replace('\n', "\n    "));
        let (one, two) = (module("one", WAITS), module("two", &visible));
        assert_eq!(since(&[(A, &one)], &[(A, &two), (B, WAITS)]), [], "another module gets a test with the name of the one that moved");
        let (test, unix) = (format!("#[cfg(test)]\n{one}"), format!("#[cfg(unix)]\n{}", module("one", &visible)));
        assert_eq!(since(&[(A, &test)], &[(A, &unix), (B, WAITS)]), [], "a module with another cfg gets one");
        let gated = "#[cfg(a = \"b\")]\n#[allow(c)]\nmod m {\n    #[cfg_attr(d, cfg(e))]\n    fn f() {}\n}\nproptest! {\n    fn f() {}\n}\n";
        let side = Side::read(gated);
        let scopes: Vec<&str> = side.items.iter().map(|item| item.scope.as_str()).collect();
        assert_eq!(scopes, ["#[cfg(a=\"b\")]modm{#[cfg_attr(d,cfg(e))]", "proptest!{"]);
        let beside = format!("{edited}mod old {{\n    use super::*;\n\n    {}\n}}\n", WAITS.trim_end().replace('\n', "\n    "));
        assert_eq!(since(&[(A, WAITS)], &[(A, &beside)]), [sleep(A, 13)], "in a module below the edited code");
        let c = "crates/c/src/tests.rs";
        assert_eq!(since(&[(A, WAITS)], &[(B, WAITS), (c, WAITS)]), [sleep(c, 4)], "one removal stands for one addition");
        let twice = format!("{WAITS}\n{WAITS}");
        // Two tests with one name are a hit of `name-clash` too.
        let sleeps = since(&[(A, WAITS)], &[(A, &twice)]).into_iter().filter(|(.., rule)| *rule == "sleep").count();
        assert_eq!(sleeps, 1, "beside the code it copies");
    }

    #[test]
    fn the_edited_lines_of_a_moved_test_count() {
        let more = WAITS.replace("    thread::sleep(D);\n", "    thread::sleep(D);\n    thread::sleep(E);\n");
        assert_eq!(since(&[(A, WAITS)], &[(B, &more)]), [sleep(B, 5)], "a line added");
        let longer = WAITS.replace("sleep(D)", "sleep(2 * D)");
        assert_eq!(since(&[(A, WAITS)], &[(B, &longer)]), [sleep(B, 4)], "a line changed");
        let checks = "#[test]\nfn reads() {\n    let n = read();\n    assert_eq!(n, 1);\n}\n";
        let lost = checks.replace("    assert_eq!(n, 1);\n", "");
        assert_eq!(since(&[(A, checks)], &[(B, &lost)]), [(B.to_owned(), 2, "no-assertion")], "a line taken out");
        let fresh = format!("{WAITS}\n{}", WAITS.replace("waits", "fresh").replace("start()", "begin()"));
        assert_eq!(since(&[(A, WAITS)], &[(B, &fresh)]), [sleep(B, 11)], "a new test beside it");
        let imports = |name: &str| format!("#[test]\nfn reads() {{\n    use crate::{name} as run;\n    run();\n}}\n");
        let (first, second) = (imports("first"), imports("second"));
        assert_eq!(since(&[(A, &first)], &[(A, &second)]), [(A.to_owned(), 2, "no-assertion")], "another import in place");
        assert_eq!(since(&[(A, &first)], &[(B, &second)]), [], "another import with the move");
        let calls = |name: &str, call: &str| imports(name).replace("    run();\n", &format!("    {call};\n").repeat(3));
        let broken = calls("first", "run(\n        1,\n        2,\n        3,\n    )");
        let visible = calls("second", "run(1, 2, 3)").replace("fn reads", "pub(crate) fn reads");
        assert_eq!(since(&[(A, &broken)], &[(A, &visible)]), [(A.to_owned(), 2, "no-assertion")], "another import and visibility in place");
        let blocks = |a: &str, b: &str| {
            let block = |name: &str| format!("    {{\n        use crate::{name} as run;\n        run();\n    }}\n");
            format!("#[test]\nfn reads() {{\n{}{}}}\n", block(a), block(b))
        };
        let swapped = since(&[(A, &blocks("first", "second"))], &[(A, &blocks("second", "first"))]);
        assert_eq!(swapped, [(A.to_owned(), 2, "no-assertion")], "the imports of two blocks swapped");
        let listed = first.replace("first as run", "{first as run, last}");
        let broken = first.replace("first as run", "{\n        first as run,\n        last,\n    }");
        assert_eq!(since(&[(A, &listed)], &[(A, &broken)]), [], "an import with other line breaks");
    }

    #[test]
    fn a_hit_that_the_new_place_causes_counts() {
        let helper = "fn near(a: u8) {\n    assert_eq!(a, 1);\n}\n";
        let test = "#[test]\nfn reads() {\n    near(read());\n}\n";
        let both = format!("{helper}\n{test}");
        assert_eq!(since(&[(A, &both)], &[(A, helper), (B, test)]), [(B.to_owned(), 2, "no-assertion")], "without its helper");
        assert_eq!(since(&[(A, &both)], &[(B, &both)]), [], "with its helper");
        let search = "fn read(mut s: &str) {\n    while s.find('a') < s.find('b') {\n        s = &s[1..];\n    }\n}\n";
        let (lib, new) = ("crates/a/src/lib.rs", "crates/b/src/lib.rs");
        assert_eq!(since(&[(lib, search)], &[(new, search)]), [], "a loop that shipped");
        assert_eq!(since(&[(A, search)], &[(new, search)]), [(new.to_owned(), 2, "paired-search")], "a loop that only tests had");
    }

    #[test]
    fn code_that_leaves_does_not_change_the_tests_around_it() {
        let quiet = |name: &str| format!("#[test]\nfn {name}() {{\n    let _ = read();\n}}\n");
        let (one, two) = (quiet("one"), quiet("two"));
        let (before, after) = (format!("{one}{WAITS}{two}"), format!("{one}{two}"));
        assert_eq!(since(&[(A, &before)], &[(A, &after), (B, WAITS)]), []);
        let module = |inner: &str| format!("{one}#[cfg(test)]\nmod inner {{\n    use super::*;\n\n{inner}}}\n{two}");
        let before = module(WAITS);
        assert_eq!(since(&[(A, &before)], &[(A, &after), (B, WAITS)]), [], "with the module around it");
        let before = module(&format!("{WAITS}{}", quiet("three")));
        assert_eq!(since(&[(A, &before)], &[(A, &after), (B, WAITS)]), [], "with a test that is deleted");
        let added = format!("{after}{}", quiet("three"));
        assert_eq!(since(&[(A, &before)], &[(A, &added), (B, WAITS)]), [], "three moves out of the module");
        assert_eq!(since(&[(A, &after)], &[(A, &added)]), [(A.to_owned(), 10, "no-assertion")], "three is new");
    }

    #[test]
    fn a_parameter_that_the_command_loses_makes_a_new_hit() {
        let cmd = "crates/engine/src/cmd/a.rs";
        let spec = |text: &str| {
            format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n        cmd!(\"a.set\", \"Set\", [], None, \"{text}\", ok, run),\n    ]\n}}\n")
        };
        let test = "#[test]\nfn sets() {\n    s.execute(\"a.set\", json!({\"size\": 1})).unwrap();\n    assert_eq!(s.size(), 1);\n}\n";
        let hit = |line| (B.to_owned(), line, "unlisted-param");
        let (with, without) = (spec("{size?: pt, align?}"), spec("{align?}"));
        assert_eq!(since(&[(cmd, &with), (A, test)], &[(cmd, &without), (B, test)]), [hit(3)], "with the move");
        assert_eq!(since(&[(cmd, &without), (A, test)], &[(cmd, &without), (B, test)]), [], "before the move");
        let two = test.replace("\"size\": 1", "\"size\": 1, \"bold\": 2");
        assert_eq!(since(&[(cmd, &with), (A, &two)], &[(cmd, &without), (B, &two)]), [hit(3)], "beside one that it never had");
    }

    #[test]
    fn an_import_that_starts_to_need_the_command_makes_a_new_hit() {
        let (cmd, kit) = ("crates/engine/src/cmd/a.rs", "crates/testkit/src/fixtures.rs");
        let spec = "pub fn specs() -> Vec<CommandSpec> {\n    vec![\n        cmd!(\"a.set\", \"Set\", [], None, \"{align?}\", ok, run),\n    ]\n}\n";
        let helpers = "pub fn exec(s: &mut Session, id: &str, p: Value) -> Value {\n    s.execute(id, &p).unwrap()\n}\n\npub fn try_exec(s: &mut Session, id: &str, p: Value) -> Result<Value> {\n    s.execute(id, &p)\n}\n";
        let test = |helper: &str| {
            format!(
                "use vectorcraft_testkit::fixtures::{helper} as run;\n\n#[test]\nfn sets() {{\n    let set = run(&mut s, \"a.set\", json!({{\"size\": 1}}));\n    assert_eq!(s.size(), 1);\n}}\n"
            )
        };
        let (open, strict) = (test("try_exec"), test("exec"));
        let edited = strict.replace("assert_eq!(s.size(), 1)", "assert_eq!(s.size(), 2)");
        let [a, b] = [(cmd, spec), (kit, helpers)];
        let found = since(&[a, b, (A, &open)], &[a, b, (A, &strict)]);
        assert_eq!(found, [(A.to_owned(), 5, "unlisted-param")], "only the import changes");
        assert_eq!(since(&[a, b, (A, &strict)], &[a, b, (A, &edited)]), [], "the import was there before");
    }

    #[test]
    fn words_that_become_a_message_with_the_move_make_a_new_hit() {
        let code = "crates/a/src/load.rs";
        let to = "crates/a/src/load/tests.rs";
        let test = "#[test]\nfn cuts() {\n    assert!(notes()[0].contains(\"the rest was left out\"));\n}\n";
        let message = |text: &str| format!("pub(crate) const CUT: &str = \"{text}\";\n");
        let (same, other) = (message("the rest was left out at the limit"), message("some of the rows were dropped"));
        assert_eq!(since(&[(code, &same), (A, test)], &[(code, &same), (to, test)]), [], "a message before the move");
        assert_eq!(since(&[(code, &other), (A, test)], &[(code, &same), (to, test)]), [(to.to_owned(), 3, "copied-message")]);
    }

    #[test]
    fn other_line_breaks_are_the_same_code() {
        let test = |call: &str| format!("#[test]\nfn waits() {{\n    let n = {call};\n    assert_eq!(n, 1);\n}}\n");
        let (long, short) = (test("run(\n        first,\n        thread::sleep(D),\n    )"), test("run(first, thread::sleep(D))"));
        assert_eq!(since(&[(A, &long)], &[(B, &short)]), []);
        assert_eq!(since(&[(A, &short)], &[(B, &long)]), []);
        // The `);` of the first call is not that of the second one.
        let calls = |one: &str, two: &str| format!("#[test]\nfn waits() {{\n    {one};\n    {two};\n    assert_eq!(count(), 2);\n}}\n");
        let before = calls("run(\n        first,\n        thread::sleep(D),\n    )", "run(second, thread::sleep(E))");
        let after = calls("run(first, thread::sleep(D))", "run(\n        second,\n        thread::sleep(E),\n    )");
        assert_eq!(since(&[(A, &before)], &[(B, &after)]), [], "one call joined and the other broken");
        let tuple = test("(\n        thread::sleep(D),\n    )");
        assert_eq!(since(&[(A, &tuple)], &[(B, &test("(thread::sleep(D),)"))]), [], "a tuple of one element");
        assert_eq!(since(&[(A, &tuple)], &[(B, &tuple.replace("(D),", "(D)"))]), [sleep(B, 4)], "no tuple without its comma");
        let given = |tuple: &str| test(&format!("'done: loop {{\n        break 'done {tuple};\n    }}"));
        let broken = given("(\n            thread::sleep(D),\n        )");
        assert_eq!(since(&[(A, &broken)], &[(B, &given("(thread::sleep(D),)"))]), [], "a tuple after a label");
    }

    #[test]
    fn a_line_is_compared_without_its_indentation_and_visibility() {
        let keys = |src: &str| line_keys(src, &mask(src));
        assert_eq!(keys("    pub(in crate::a) fn f( ) {\n\n}"), keys("fn f() {\n\n}"));
        assert_eq!(keys("struct S(\n    pub (A, B),\n);"), keys("struct S(\n    (A, B),\n);"), "a visible tuple");
        assert_ne!(keys("f(n as u64)"), keys("f(nasu64)"), "two words");
        assert_ne!(keys("a & &b"), keys("a && b"), "two operators");
        assert_eq!(keys("f::<A<B> >()"), keys("f::<A<B>>()"));
        assert_eq!(keys("a*-b"), keys("a * -b"), "operators that never read as one");
        assert_eq!(joined(&keys("a\n    & &b"), 1..=2).0, joined(&keys("a & &b"), 1..=1).0);
        assert_eq!(joined(&keys("n as\n    u64"), 1..=2).0, joined(&keys("n as u64"), 1..=1).0);
        let whole = |src: &str| joined(&keys(src), 1..=src.lines().count()).0;
        let starts = [
            ("f", false),
            ("f::<A>", false),
            ("vec!", false),
            ("break 'done f", false),
            ("&mut ", true),
            ("return ", true),
            ("break ", true),
            ("break 'done ", true),
            ("&'static ", true),
            ("&'a ", true),
            ("&'_ ", true),
            ("fn f() -> ", true),
            ("f(b, ", true),
        ];
        for element in ["f::<Vec<A>, B>(a)", "|a, b| c", "move |a, b| -> R<(), ()> { c }"] {
            assert_ne!(whole(&format!("(\n    {element},\n)")), whole(&format!("({element})")), "{element}");
        }
        assert_eq!(whole("r#match(\n    a,\n)"), whole("r#match(a)"));
        for (start, tuple) in starts {
            assert_eq!(whole(&format!("{start}(\n    a,\n)")) == whole(&format!("{start}(a)")), !tuple, "{start}");
            assert_eq!(whole(&format!("{start}(\n    a,\n)")) == whole(&format!("{start}(a,)")), tuple, "{start}");
            assert_eq!(whole(&format!("{start}(\n    a,\n    b,\n)")), whole(&format!("{start}(a, b)")), "{start}");
        }
        assert_ne!(keys("f(\"a b\")"), keys("f(\"ab\")"), "the spaces of a literal");
        assert_ne!(keys("f(\"\n  a\")"), keys("f(\"\na\")"), "the indentation inside a literal");
        assert_eq!(keys("use a::{\n    b,\n};\nf();"), [None, None, None, Some("f();".to_owned())]);
        let (note, code) = ("// a\nb();", "// a b();");
        assert_ne!(joined(&keys(note), 1..=2).0, joined(&keys(code), 1..=1).0, "code that becomes a comment");
    }

    #[test]
    fn items_reach_from_their_notes_to_their_end() {
        let src = "//! A file.\n\nuse a::b;\n\n// Why.\n#[cfg(unix)]\npub const fn f() -> [u8; 2] {\n    [1, 2]\n}\n\nconst N: S = S { n: 1 };\n\
                   impl<T: Fn() -> u8> S<T> {\n    /// Reads.\n    fn get(&self) {}\n}\nmod m {\n    static mut X: u8 = 1;\n}\n\
                   proptest! {\n    #![config(c)]\n    #[test]\n    fn p(x in 0..9u8) {}\n}\nthread_local! {\n    static T: u8 = 1;\n}\nunsafe extern \"C\" {\n    fn c();\n}\n";
        let side = Side::read(src);
        let found: Vec<(&str, &str, usize, usize)> = side.items.iter().map(|i| (i.kind, i.name.as_str(), i.first, i.last)).collect();
        assert_eq!(
            found,
            [
                ("fn", "f", 5, 9),
                ("const", "N", 11, 11),
                ("fn", "get", 13, 14),
                ("static", "X", 17, 17),
                ("fn", "p", 21, 22),
                ("macro", "thread_local", 24, 26),
                ("extern", "", 27, 29),
            ]
        );
    }

    #[test]
    fn equal_lines_are_paired_in_order() {
        assert_eq!(common(&["a", "b", "c", "d"], &["a", "c", "x", "d"]), [(0, 0), (2, 1), (3, 3)]);
        // Too many different lines to compare: only the equal ends are paired, not the line in the middle.
        let text = |other: &'static str| {
            let mut lines = vec![other; 2003];
            (lines[0], lines[1000], lines[2002]) = ("first", "same", "last");
            lines
        };
        assert_eq!(common(&text("a"), &text("b")), [(0, 0), (2002, 2002)]);
    }
}
