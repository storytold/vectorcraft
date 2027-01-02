//! The `lossy-check` rule: the text of a path that is checked, opened or made into a path again.
//!
//! `to_string_lossy()` and `display()` write `U+FFFD` for each part of a name that is not valid Unicode, so
//! the text names another file, most often one that is not there. A check of that text is not about the file
//! that the path opens, and a path made from it opens another file.
//!
//! In code that ships, the rule reports a call of one of [`CHECKS`], of a function of `std` that opens, changes
//! or looks up a file, or of `Path::new` or `PathBuf::from`, when it is given such text: in the call, through the
//! locals that hold it, or from a function, a closure or a method of the file whose body is one expression. It
//! also reports a `format!` with the text of a path among its values.
//! A call by name counts when a `use` starting with `std` or `::std` imports the function directly from `fs` or
//! `path`, including under an alias.
//!
//! `to_str()` gives no text for such a path. A check whose argument a closure or a pattern takes from it
//! (`path.to_str().is_some_and(|text| check_read(text).is_ok())`) is not made then, and is reported too.
//! Code that gives an `Err` for such a path refuses it and is not reported: `to_str().ok_or(…)?`, or an `Err` in the
//! `else` of the pattern, in the arm of the `None` or as the first argument of `map_or`. Code whose `Err` a later
//! method of the same expression takes away, as `unwrap_or(Ok(()))` does, is reported.
//!
//! A type or a module of the file that has the name of one in `std` counts as the file's own where the path of a
//! call leads to it.
//!
//! It does not find text that comes from a field, a parameter, an `if`, a `match`, another file or a method
//! that is passed as a value (`map(Path::to_string_lossy)`), or the text that a function of the project with a
//! `&str` opens. The checks take every `AsRef<Path>`, which the `Cow<str>` of `to_string_lossy` is not, so a
//! call with that value does not compile. The rule is for the texts that do.

use super::flow::{
    Callable, KEYWORDS, Source, Span, arguments, bare, binding, block_expression, callables, called, closure_body, is_declared, is_method,
    name_before, path_start, receiver, source, value_of, whole_call,
};
use super::loops::{is_word, shipped};
use super::name_scopes::{Arm, binders};
use super::random_source::captured;
use super::shared_process::{Scope, scope_at, use_tree};
use super::thread_spawn::ends_with_word;
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, is_assignment, let_pattern_end, matching, name_at, skip_turbofish, skip_ws,
    split_args, statement_end, statement_start, words,
};

/// The functions that check whether a path may be read or written. `resolve`, which finds the place that a
/// path leads to, counts as `file_access::resolve`: other code has functions of that name.
const CHECKS: [&str; 8] =
    ["check_read", "check_resolved", "check_write", "check_write_unguarded", "check_write_unrecorded", "may_read", "may_write", "may_write_file"];

/// The methods that give the text of a path, also of one that is not valid Unicode.
const TEXT_OF_PATH: [&str; 2] = ["to_string_lossy", "display"];

/// The methods that give the same text as another type.
const SAME_TEXT: [&str; 7] = [".as_ref()", ".as_str()", ".clone()", ".into()", ".into_owned()", ".to_owned()", ".to_string()"];

/// The functions of `std::fs` and its modules for one system that take two paths. The others take one.
const TWO_PATHS: [&str; 7] = ["copy", "hard_link", "rename", "soft_link", "symlink", "symlink_dir", "symlink_file"];

/// How many locals and functions the text is followed through.
const STEPS: usize = 4;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !TEXT_OF_PATH.iter().chain(&["to_str"]).any(|name| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let code = Code { file, all: callables(&m), imports: path_imports(&m), m: &m };
    let mut hits = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        let check = CHECKS.contains(&name.as_str()) || name == "resolve" && m[..at].ends_with(b"file_access::");
        let paths = match check {
            true => usize::MAX,
            false if method => usize::from(name == "open" && code.is_options(receiver(&m, at))),
            false if !m[..at].trim_ascii_end().ends_with(b"::") => code.imported_paths(at, &name),
            false => code.opened_paths(at, &name),
        };
        // Most calls take no path.
        let given = if paths == 0 { vec![] } else { arguments(&m, at) };
        let lossy = given.iter().take(paths).find_map(|&argument| code.text_behind(argument, STEPS));
        let partial = || given.iter().filter(|_| check).find_map(|&argument| code.text_or_none(argument));
        let (made, why) = match lossy {
            Some(made) => (made, "is given the text of a path, which names another file when the path is not valid Unicode"),
            None => match partial() {
                Some(made) => (made, "is given the text of `to_str()`, so a path that is not valid Unicode is not checked"),
                None => continue,
            },
        };
        let mut hit = file.hit(at, Rule::LossyCheck, "", format!("`{name}` {why}"));
        hit.gates.extend(made.into_iter().flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to.saturating_sub(1))));
        hits.push(hit);
    }
    hits
}

/// Returns the number of leading arguments that the function takes as paths.
fn path_count(owner: &str, name: &str) -> usize {
    match (owner, name) {
        ("fs", name) if TWO_PATHS.contains(&name) => 2,
        ("fs", _) | ("File", "create" | "create_new" | "open") | ("Path", "new") | ("PathBuf", "from") | ("path", "absolute") => 1,
        _ => 0,
    }
}

/// A function that a `use` brings in from `std::fs` or `std::path`.
struct PathImport {
    /// Its name in the file.
    name: String,
    /// Where the `use` is, as [`scope_at`] gives it.
    scope: Vec<String>,
    /// The [`path_count`] of the function.
    paths: usize,
}

/// Finds direct imports of path functions in the code that ships.
fn path_imports(m: &[u8]) -> Vec<PathImport> {
    let mut imports = vec![];
    for at in words(m, b"use", 0, m.len()) {
        let from = skip_ws(m, at + "use".len());
        let root = if m[from..].starts_with(b"::") { from + 2 } else { from };
        let (start, end) = name_at(m, root);
        if &m[start..end] != b"std" {
            continue;
        }
        let mut names = vec![];
        use_tree(m, (from, statement_end(m, from)), &[], &mut names);
        for (name, path) in names {
            let [_, owner, function] = path.as_slice() else { continue };
            let paths = if matches!(owner.as_str(), "fs" | "path") { path_count(owner, function) } else { 0 };
            if paths > 0 && name != "_" {
                imports.push(PathImport { name, scope: scope_at(m, at), paths });
            }
        }
    }
    imports
}

/// The code that ships, with what the rule looks up in it.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
    imports: Vec<PathImport>,
}

impl Code<'_> {
    /// How many of the first arguments of the call of the function `name` at `at` are paths that `std` opens, changes,
    /// looks up or makes a path of. None, when the path of the call leads to a type or a module of the file that has
    /// the name of the one in `std`.
    fn opened_paths(&self, at: usize, name: &str) -> usize {
        let m = self.m;
        let Some(head) = m[path_start(m, at)..at].strip_suffix(b"::").and_then(|head| std::str::from_utf8(head).ok()) else { return 0 };
        let owner = head.rsplit("::").next().unwrap_or(head);
        let count = path_count(owner, name);
        let own = || Scope::of_types(self.file, m, owner).is_some_and(|scope| scope.holds(self.file, head, at));
        if count > 0 && own() { 0 } else { count }
    }

    /// Returns the number of path arguments for a call by its imported name. A function or a binding can hide that name.
    fn imported_paths(&self, at: usize, name: &str) -> usize {
        let mut scope = None;
        let in_scope = |import: &&PathImport| {
            import.name == name
                && scope
                    .get_or_insert_with(|| scope_at(self.m, at))
                    .strip_prefix(import.scope.as_slice())
                    .is_some_and(|inside| inside.iter().all(|part| part.starts_with('{')))
        };
        let import = self.imports.iter().filter(in_scope).max_by_key(|import| import.scope.len());
        let Some(import) = import else { return 0 };
        if is_declared(self.m, at) || binding(self.m, &self.all, name, at).is_some() || !called(self.file, &self.all, name, at).is_empty() {
            return 0;
        }
        import.paths
    }

    /// Looks for `OpenOptions` or `File::options` in the expression or in the value of the local it starts with.
    fn is_options(&self, span: Span) -> bool {
        let m = self.m;
        let named = |(from, to): Span| {
            !words(m, b"OpenOptions", from, to).is_empty()
                || words(m, b"options", from, to).into_iter().any(|at| {
                    let prefix = m[from..at].trim_ascii_end().strip_suffix(b"::");
                    prefix.is_some_and(|owner| ends_with_word(owner.trim_ascii_end(), "File"))
                })
        };
        let (from, to) = name_at(m, span.0);
        named(span) || from < to && self.local(&m[from..to], from).is_some_and(named)
    }

    /// The expressions that lead from the one at `span` to the text of a path. `None` when it gives something else.
    fn text_behind(&self, span: Span, steps: usize) -> Option<Vec<Span>> {
        let m = self.m;
        let (from, to) = value(m, span);
        if from == to {
            return None;
        }
        if is_text_of_path(m, (from, to)) {
            return Some(vec![(from, to)]);
        }
        let steps = steps.checked_sub(1)?;
        let behind: Vec<Span> = if name_at(m, from) == (from, to) {
            vec![self.local(&m[from..to], from)?]
        } else if let Some(arguments) = format_arguments(m, (from, to)) {
            let named = captured(self.file.src, m, &arguments).into_iter().filter_map(|(at, name)| self.local(name, at));
            arguments.iter().skip(1).map(|&argument| given(m, argument)).chain(named).collect()
        } else {
            self.given_by_call((from, to))
        };
        let mut found = behind.into_iter().find_map(|behind| self.text_behind(behind, steps))?;
        found.push((from, to));
        Some(found)
    }

    /// What the expression gives when it is one call: the values of the functions, closures and methods of the file
    /// that it can be, and for the `from` of a text its argument. A method counts when it takes `self` alone.
    fn given_by_call(&self, (from, to): Span) -> Vec<Span> {
        let m = self.m;
        if let Some((at, name)) = whole_call(m, (from, to)) {
            let path = &m[path_start(m, at)..at];
            if name == "from" && (path.ends_with(b"String::") || path.ends_with(b"Cow::")) {
                return arguments(m, at);
            }
            return called(self.file, &self.all, &name, at).into_iter().filter_map(|own| value_of(m, &self.all[own])).collect();
        }
        let Some(head) = m[from..to].strip_suffix(b"()") else { return vec![] };
        let Some(name) = name_before(head).filter(|&at| head[..at].trim_ascii_end().ends_with(b".")) else { return vec![] };
        let own = |c: &&Callable| c.name.as_bytes() == &head[name..] && is_method(c) && c.params.len() == 1;
        self.all.iter().filter(own).filter_map(|c| value_of(m, c)).collect()
    }

    /// The expression with `to_str()` whose text, when it gives one, the name at `span` is: in a closure that a method
    /// of the `Option` runs, or through the `Some(…)` of a `let` or of a `match` arm. `None` when a path without text
    /// leads to an `Err` there.
    fn text_or_none(&self, span: Span) -> Option<Vec<Span>> {
        let m = self.m;
        let (from, to) = value(m, span);
        let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| !name.is_empty() && name_at(m, from) == (from, to))?;
        let (bound, None) = binding(m, &self.all, name, from)? else { return None };
        let (option, refused) = if m[bound] == b'|' {
            let open = enclosing_open(m, bound).filter(|&open| m[open] == b'(')?;
            let method = name_before(m[..open].trim_ascii_end()).filter(|&at| m[..at].trim_ascii_end().ends_with(b"."))?;
            (receiver(m, method), method_refuses(m, method, open))
        } else if is_word(m, bound, b"let") {
            let equals = let_pattern_end(m, bound + "let".len());
            let some = m[bound + "let".len()..equals].trim_ascii().starts_with(b"Some");
            let option = (some && is_assignment(m, equals)).then(|| let_value(m, equals + 1))?;
            (option, let_refuses(m, bound, option.1))
        } else {
            let open = enclosing_open(m, bound).filter(|&open| m[open] == b'{')?;
            let (start, _) = block_expression(m, open)?;
            let option = is_word(m, start, b"match").then_some((start + "match".len(), open))?;
            (option, match_refuses(m, open))
        };
        let option = bare(m, option);
        (!refused && m[option.0..option.1].ends_with(b".to_str()")).then(|| vec![option, (from, to)])
    }

    /// The value of the local that `name` is at `at`.
    fn local(&self, name: &[u8], at: usize) -> Option<Span> {
        let name = std::str::from_utf8(name).ok().filter(|name| !KEYWORDS.contains(name))?;
        let Source::Let(value) = source(self.m, &self.all, name, at)? else { return None };
        Some(value)
    }
}

/// Whether the method at `at` with its arguments in the parentheses from `open`, one of an `Option`, gives an `Err` for
/// a `None`: as its first argument, or through the `ok_or` after it.
fn method_refuses(m: &[u8], at: usize, open: usize) -> bool {
    let Some(end) = matching(m, open).map(|close| close + 1) else { return false };
    if matches!(m[at..open].trim_ascii_end(), b"map_or" | b"map_or_else") {
        let first = arguments(m, at).first().copied();
        return first.is_some_and(|first| refuses(m, (closure_body(m, first).unwrap_or(first.0), first.1), end));
    }
    let next = skip_ws(m, end);
    if m.get(next) != Some(&b'.') {
        return false;
    }
    let (from, to) = name_at(m, next + 1);
    matches!(&m[from..to], b"ok_or" | b"ok_or_else") && call_end(m, to).is_some_and(|end| keeps_error(m, end))
}

/// The end of the call whose name ends at `at`, after its arguments.
fn call_end(m: &[u8], at: usize) -> Option<usize> {
    let open = skip_turbofish(m, skip_ws(m, at));
    matching(m, open).filter(|_| m[open] == b'(').map(|close| close + 1)
}

/// Whether the `Err` of the expression that ends at `end` is still there after the methods that follow it: `.map(…)`
/// keeps it, and `.unwrap_or(…)` does not.
fn keeps_error(m: &[u8], end: usize) -> bool {
    let next = skip_ws(m, end);
    if m.get(next) != Some(&b'.') {
        return true;
    }
    let (from, to) = name_at(m, next + 1);
    match &m[from..to] {
        b"expect" | b"unwrap" => true,
        b"and" | b"and_then" | b"context" | b"inspect" | b"inspect_err" | b"map" | b"map_err" | b"with_context" => {
            call_end(m, to).is_some_and(|end| keeps_error(m, end))
        }
        _ => false,
    }
}

/// Whether the code gives an `Err` when the pattern of the `let` at `at`, whose value ends at `end`, does not match: in
/// the `else`, or in the code after the block of an `if let` without one.
fn let_refuses(m: &[u8], at: usize, end: usize) -> bool {
    let other = if is_word(m, end, b"else") {
        end
    } else {
        let Some((_, close)) = binders(m).condition_scope(at) else { return false };
        let next = skip_ws(m, close + 1);
        if !is_word(m, next, b"else") {
            let end = block_close(m, close + 1);
            return refuses(m, (close + 1, end), end + 1);
        }
        next
    };
    let block = skip_ws(m, other + "else".len());
    m.get(block) == Some(&b'{') && matching(m, block).is_some_and(|close| refuses(m, (block, close + 1), close + 1))
}

/// Whether the `match` with its arms in the braces from `open` gives an `Err` for a `None`.
fn match_refuses(m: &[u8], open: usize) -> bool {
    let Some(end) = matching(m, open).map(|close| close + 1) else { return false };
    let binders = binders(m);
    let takes_none = |arm: &&Arm| {
        let other = m[arm.start..arm.guard].trim_ascii() == b"_";
        arm.owner.is_some_and(|(at, _)| at == open) && (other || !words(m, b"None", arm.start, arm.guard).is_empty())
    };
    for arm in binders.arms().iter().filter(takes_none) {
        if !refuses(m, (arm.arrow + "=>".len(), arm.end), end) {
            return false;
        }
        // An arm without a guard takes each `None` that is left.
        if arm.guard == arm.arrow {
            return true;
        }
    }
    false
}

/// Whether the block or the expression in `span` always returns an `Err`, or gives one to the expression that ends at
/// `whole` and that keeps it ([`keeps_error`]).
fn refuses(m: &[u8], span: Span, whole: usize) -> bool {
    let (mut from, mut to) = bare(m, span);
    if m[from..to].starts_with(b"{") && matching(m, from) == Some(to - 1) {
        (from, to) = (from + 1, to - 1);
    }
    let returned = |at: usize| (at + "return".len(), statement_end(&m[..to.min(block_close(m, at))], at));
    if !words(m, b"return", from, to).into_iter().all(|at| is_error(m, returned(at))) {
        return false;
    }
    if [&b"break"[..], b"continue"].iter().any(|word| !words(m, word, from, to).is_empty()) {
        return false;
    }
    let code = m[from..to].trim_ascii_end();
    let last = code.strip_suffix(b";").unwrap_or(code).trim_ascii_end();
    let end = from + last.len();
    let Some(open) = enclosing_open(m, end.saturating_sub(1)).filter(|&open| last.ends_with(b")") && from <= open) else { return false };
    let start = skip_ws(m, statement_start(m, from, open));
    if is_word(m, start, b"return") {
        return is_error(m, (start + "return".len(), end));
    }
    // `Err(…);` drops the error.
    !code.ends_with(b";") && is_error(m, (start, end)) && keeps_error(m, whole)
}

/// Whether the expression is a whole `Err(…)`, also after the type (`Result::Err(…)`).
fn is_error(m: &[u8], span: Span) -> bool {
    let (from, to) = bare(m, span);
    let Some(at) = words(m, b"Err", from, to).into_iter().next() else { return false };
    let path = &m[from..at];
    let open = skip_turbofish(m, skip_ws(m, at + "Err".len()));
    (path.is_empty() || path.ends_with(b"Result::")) && path_start(m, at) == from && m.get(open) == Some(&b'(') && matching(m, open) == Some(to - 1)
}

/// The value of a `let` that starts at `from`: up to its `;`, its `else`, the block after it or the `&&` of a chain.
fn let_value(m: &[u8], from: usize) -> Span {
    let mut end = from;
    while end < m.len() && !matches!(m[end], b';' | b'{') && !m[end..].starts_with(b"&&") && !is_word(m, end, b"else") {
        end = if matches!(m[end], b'(' | b'[') { matching(m, end).map_or(m.len(), |close| close + 1) } else { end + 1 };
    }
    (from, end)
}

/// The text and the values of the expression, when it is a whole `format!`.
fn format_arguments(m: &[u8], (from, to): Span) -> Option<Vec<Span>> {
    let (at, name, _) = calls_at(m, from, to).into_iter().next()?;
    let open = skip_ws(m, at + name.len());
    (at == from && name == "format!" && matching(m, open) == Some(to - 1)).then(|| split_args(m, open + 1, to - 1))
}

/// The value of an argument of a `format!`, without the name that stands in front of it (`dir = shown`).
fn given(m: &[u8], (from, to): Span) -> Span {
    let equals = skip_ws(m, name_at(m, from).1);
    if equals < to && is_assignment(m, equals) { (equals + 1, to) } else { (from, to) }
}

/// The expression without what keeps its text: borrows, dereferences, parentheses and [`SAME_TEXT`].
fn value(m: &[u8], span: Span) -> Span {
    let (mut from, mut to) = bare(m, span);
    loop {
        if m[from..to].starts_with(b"*") {
            (from, to) = bare(m, (from + 1, to));
        } else if let Some(same) = SAME_TEXT.iter().find_map(|method| m[from..to].strip_suffix(method.as_bytes())) {
            (from, to) = bare(m, (from, from + same.len()));
        } else {
            return (from, to);
        }
    }
}

/// Whether the expression is the text of a path, or a `format!` that has one among its values.
fn is_text_of_path(m: &[u8], (from, to): Span) -> bool {
    let calls = calls_at(m, from, to);
    let formatted = calls.first().is_some_and(|(at, name, _)| *at == from && name == "format!");
    // Where the name of the method that gives the value of the whole expression ends.
    let last = m[from..to].strip_suffix(b"()").map(|head| from + head.len());
    calls.iter().any(|(at, name, method)| *method && TEXT_OF_PATH.contains(&name.as_str()) && (formatted || last == Some(at + name.len())))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "lossy-check").collect()
    }

    /// The number of hits in a function with `body`, in a file that also shows the text of a path.
    fn in_function(body: &str) -> usize {
        let label = "fn label(dir: &Path) -> String {\n    dir.display().to_string()\n}\n";
        hits_in("crates/x/src/files.rs", &format!("{label}fn read(dir: &Path, text: &str) -> Result<(), String> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_check_of_the_text_of_a_path_is_reported() {
        for body in [
            "    check_read(&dir.to_string_lossy())",
            "    crate::file_access::check_write(&dir.join(\"a\").to_string_lossy().into_owned())",
            "    check_write_unrecorded(&dir.display().to_string())",
            "    check_write_unguarded(&*dir.to_string_lossy())",
            "    fileio::may_write(&(dir.to_string_lossy()))",
            "    fileio::may_write_file(dir.to_string_lossy().as_ref())",
            "    may_read(scope, &dir.to_string_lossy())",
            "    roots.check_resolved(&dir.to_string_lossy(), Access::Read).map(drop)",
            "    crate::file_access::resolve(&dir.to_string_lossy()).map(drop)",
            "    check_read(\n        &dir\n            .join(\"a\")\n            .to_string_lossy()\n            .into_owned(),\n    )",
            "    files.iter().try_for_each(|file| check_read(&file.to_string_lossy()))",
            // Through locals.
            "    let file = dir.to_string_lossy();\n    check_read(&file)",
            "    let file = dir.to_string_lossy().into_owned();\n    let name = file.clone();\n    check_write(&name)",
            "    let create = |to: &Path| {\n        let to = to.to_string_lossy();\n        check_write(&to)\n    };\n    create(dir)",
            // Through a closure, and as a part of another text.
            "    let shown = |path: &Path| path.to_string_lossy().into_owned();\n    check_read(&shown(dir))",
            "    check_read(&format!(\"{}/a.svg\", dir.display()))",
            // Through a local in another text, which gives it as a value, by a name or in the braces.
            "    let shown = dir.to_string_lossy().into_owned();\n    check_read(&format!(\"{}/a.svg\", shown))",
            "    let shown = dir.to_string_lossy();\n    let file = format!(\"{text}/{dir}/a.svg\", dir = &shown);\n    check_read(&file)",
            "    let shown = dir.display();\n    check_read(&format!(\"{shown}/a.svg\"))",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
    }

    #[test]
    fn the_text_that_a_function_of_the_file_gives_is_found() {
        let src = "fn shown(path: &Path) -> String {\n    plain(path.to_path_buf()).to_string_lossy().into_owned()\n}\n\
                   fn read(dir: &Path) -> Result<(), String> {\n    check_read(&shown(dir))\n}\n";
        assert_eq!(hits_in("crates/x/src/files.rs", src).iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
        // The function gives the path, and the message of a refusal has its text.
        let path = src.replace("String {", "PathBuf {").replace(".to_string_lossy().into_owned()", "");
        let path = path.replace("shown(dir))", "shown(dir)).map_err(|e| format!(\"{}: {e}\", dir.display()))");
        assert!(path.contains("PathBuf {") && path.contains("map_err"), "{path}");
        assert_eq!(hits_in("crates/x/src/files.rs", &path), []);
    }

    #[test]
    fn a_path_made_of_the_text_of_a_path_is_reported() {
        for (body, found) in [
            ("    std::fs::read(dir.to_string_lossy().as_ref())", 1),
            ("    fs::rename(text, dir.display().to_string())", 1),
            ("    let file = dir.to_string_lossy().into_owned();\n    std::fs::File::open(&file)", 1),
            ("    OpenOptions::new().write(true).open(dir.display().to_string())", 1),
            ("    let mut how = std::fs::OpenOptions::new();\n    how.read(true);\n    how.open(dir.display().to_string())", 1),
            ("    File::options().read(true).open(dir.display().to_string())", 1),
            ("    let mut options = File::options();\n    options.read(true);\n    options.open(dir.display().to_string())", 1),
            ("    std::path::absolute(&*dir.to_string_lossy())", 1),
            ("    PathBuf::from(String::from(dir.to_string_lossy()))", 1),
            ("    let name: String = dir.to_string_lossy().into();\n    Path::new(&name).is_dir()", 1),
            ("    Path::new(&format!(\"{}.svg\", dir.to_string_lossy())).is_file()", 1),
            // The path itself, and its text as what a file gets.
            ("    std::fs::read(dir)", 0),
            ("    fs::write(dir, dir.display().to_string())", 0),
            ("    Path::new(text).is_dir()", 0),
            // Changed text is other text than that of the path.
            ("    PathBuf::from(dir.to_string_lossy().to_lowercase())", 0),
            // Functions of the same names that open no file.
            ("    dialog.open(dir.display().to_string())", 0),
            ("    let dialog = Dialog::new();\n    dialog.open(dir.display().to_string())", 0),
            ("    let options = Dialog::new();\n    options.open(dir.display().to_string())", 0),
            ("    read(&dir.display().to_string())", 0),
            ("    Label::new(dir.display().to_string())", 0),
        ] {
            assert_eq!(in_function(body), found, "{body}");
        }
    }

    #[test]
    fn imported_path_functions_are_reported_by_their_local_names() {
        for (import, before, call, found) in [
            ("use std::fs::read;", "", "read(dir.display().to_string())", 1),
            ("use std::{fs::{self, rename}, path::Path};", "", "rename(dir.display().to_string(), text)", 1),
            ("use std::{fs::{self, rename}, path::Path};", "", "rename(text, dir.display().to_string())", 1),
            ("use std::path::absolute;", "", "absolute(dir.display().to_string())", 1),
            ("use ::std::fs::{rename as move_file};", "", "move_file(text, dir.display().to_string())", 1),
            ("", "", "read(dir.display().to_string())", 0),
            ("use other::fs::read;", "", "read(dir.display().to_string())", 0),
            ("use {std::fs::read};", "", "read(dir.display().to_string())", 0),
            ("use std::fs::read;", "let read = |text: &str| text.len();", "read(&dir.display().to_string())", 0),
            ("use std::fs::read;", "let read = str::len;", "read(&dir.display().to_string())", 0),
            ("use std::fs::read;", "fn read(text: &str) -> usize { text.len() }", "read(&dir.display().to_string())", 0),
        ] {
            let src = format!("{import}\nfn process(dir: &std::path::Path, text: &str) {{\n    {before}\n    let _ = {call};\n}}\n");
            assert_eq!(hits_in("crates/x/src/files.rs", &src).len(), found, "{src}");
        }
    }

    #[test]
    fn a_type_of_the_file_with_the_name_of_one_of_std_opens_no_file() {
        let src = "fn add(dir: &Path) -> File {\n    File::open(&dir.display().to_string())\n}\n";
        assert_eq!(hits_in("crates/x/src/files.rs", src).len(), 1);
        let own = format!("pub struct File(String);\n{src}");
        assert_eq!(hits_in("crates/x/src/files.rs", &own), []);
        // The path names the type of `std`.
        assert_eq!(hits_in("crates/x/src/files.rs", &own.replace("File::open", "std::fs::File::open")).len(), 1);
    }

    #[test]
    fn a_type_of_another_scope_does_not_hide_the_one_of_std() {
        let open = "File::open(&dir.display().to_string());";
        for (items, call, found) in [
            ("use std::fs::File;\nmod other {\n    pub struct File;\n}", open, 1),
            ("use std::fs::File;\nfn other() {\n    struct File;\n}", open, 1),
            ("use std::fs::{self, File};\nimpl Kit for Case {\n    type File = u8;\n}", open, 1),
            ("use std::fs;\nmod other {\n    pub mod fs {}\n}", "fs::read(dir.display().to_string());", 1),
            ("mod own {\n    pub struct File;\n}\nuse own::File;", open, 0),
            ("mod own {\n    pub struct File;\n}\nuse own::*;", open, 0),
            ("mod own {\n    pub struct File;\n}", "own::File::open(&dir.display().to_string());", 0),
            // An alias opens what its type opens.
            ("mod own {\n    pub type File = std::fs::File;\n}", "own::File::open(&dir.display().to_string());", 1),
            ("use std::fs::File as Opened;\nmod own {\n    pub type File = super::Opened;\n}", "own::File::open(&dir.display().to_string());", 1),
            ("mod own {\n    pub struct Kit;\n    pub type File = Kit;\n}", "own::File::open(&dir.display().to_string());", 0),
            ("use std::fs::File;", "struct File;\n    File::open(&dir.display().to_string());", 0),
            ("mod fs;", "fs::read(&dir.display().to_string());", 0),
        ] {
            let src = format!("{items}\nfn add(dir: &Path) {{\n    {call}\n}}\n");
            assert_eq!(hits_in("crates/x/src/files.rs", &src).len(), found, "{src}");
        }
        // The module above has the type.
        let inner = |import: &str| format!("struct File;\nmod inner {{\n    {import}\n    fn add(dir: &Path) {{\n        {open}\n    }}\n}}\n");
        assert_eq!(hits_in("crates/x/src/files.rs", &inner("use super::File;")), []);
        assert_eq!(hits_in("crates/x/src/files.rs", &inner("use std::fs::File;")).len(), 1);
    }

    #[test]
    fn a_check_that_a_path_without_text_skips_is_reported() {
        for (body, found) in [
            ("    dir.to_str().map_or(Ok(()), |text| check_read(text))", 1),
            ("    dir.to_str().is_some_and(|text| check_read(text).is_ok())", 1),
            ("    dir\n        .join(\"a\")\n        .to_str()\n        .filter(move |text| may_write(text).is_ok())", 1),
            ("    if let Some(text) = dir.to_str() {\n        check_read(text)?;\n    }\n    Ok(())", 1),
            ("    if ready && let Some(text) = dir.to_str() && check_read(text).is_err() {\n        return Ok(());\n    }\n    Ok(())", 1),
            ("    let Some(text) = dir.to_str() else { return Ok(()) };\n    check_read(text)", 1),
            ("    match dir.to_str() {\n        Some(text) => check_read(text),\n        None => Ok(()),\n    }", 1),
            // The path is refused, or the check gets the path.
            ("    let text = dir.to_str().ok_or(\"not text\")?;\n    check_read(text)", 0),
            ("    dir.to_str().map_or(Ok(()), |_| check_read(dir))", 0),
            // Text from elsewhere, also in a closure or a pattern of its own.
            ("    text.strip_prefix(\"a\").map_or(Ok(()), |text| check_read(text))", 0),
            ("    dir.to_str().map_or(Ok(()), |_| names.iter().try_for_each(|name| check_read(name)))", 0),
            ("    match text.split_once('/') {\n        Some((text, _)) => check_read(text),\n        None => Ok(()),\n    }", 0),
            // Only a check has to be made for every path.
            ("    dir.to_str().map(|text| Path::new(text).is_dir())", 0),
        ] {
            assert_eq!(in_function(body), found, "{body}");
        }
    }

    #[test]
    fn a_check_that_a_path_without_text_skips_passes_when_the_path_is_refused() {
        for (body, found) in [
            ("    let Some(text) = dir.to_str() else { return Err(\"not Unicode\".into()) };\n    check_read(text)", 0),
            ("    let Some(text) = dir.to_str() else {\n        log(dir);\n        return Result::Err(bad());\n    };\n    check_read(text)", 0),
            (
                "    let Some(text) = dir.to_str() else {\n        if lax { return Ok(()); }\n        return Err(bad());\n    };\n    check_read(text)",
                1,
            ),
            ("    for dir in dirs {\n        let Some(text) = dir.to_str() else { continue };\n        check_read(text)?;\n    }\n    Err(bad())", 1),
            ("    if let Some(text) = dir.to_str() {\n        check_read(text)?;\n    } else {\n        return Err(bad());\n    }\n    Ok(())", 0),
            ("    if let Some(text) = dir.to_str() { check_read(text) } else { Err(bad(dir)) }", 0),
            ("    if let Some(text) = dir.to_str() { check_read(text) } else { Ok(()) }", 1),
            ("    if let Some(text) = dir.to_str() {\n        check_read(text)?;\n    } else {\n        Err(bad());\n    }\n    Ok(())", 1),
            ("    if let Some(text) = dir.to_str() {\n        return check_read(text);\n    }\n    Err(bad(dir))", 0),
            ("    match dir.to_str() {\n        Some(text) => check_read(text),\n        None => Err(bad(dir)),\n    }", 0),
            ("    match dir.to_str() {\n        Some(text) => check_read(text)?,\n        _ => return Err(bad(dir)),\n    }\n    Ok(())", 0),
            (
                "    match dir.to_str() {\n        Some(text) => check_read(text),\n        None if lax => Ok(()),\n        None => Err(bad()),\n    }",
                1,
            ),
            ("    dir.to_str().map_or(Err(bad(dir)), |text| check_read(text))", 0),
            ("    dir.to_str().map_or_else(|| Err(bad(dir)), |text| check_read(text))", 0),
            ("    dir.to_str().map_or_else(|| Ok(()), |text| check_read(text))", 1),
            ("    dir.to_str().map(|text| check_read(text)).ok_or(bad(dir))?", 0),
            ("    dir.to_str().map(|text| check_read(text)).unwrap_or(Ok(()))", 1),
        ] {
            assert_eq!(in_function(body), found, "{body}");
        }
    }

    #[test]
    fn a_check_that_a_path_without_text_skips_is_reported_when_later_code_drops_the_error() {
        let mapped = "    dir.to_str().map(|text| check_read(text)).ok_or(bad(dir))";
        let first = "    dir.to_str().map_or(Err(bad(dir)), |text| check_read(text))";
        let arms = "    match dir.to_str() {\n        Some(text) => check_read(text),\n        None => Err(bad(dir)),\n    }";
        for body in [mapped, first, arms] {
            for (after, found) in [
                ("", 0),
                ("?", 0),
                (".map_err(named)?", 0),
                (".and_then(|done| done).unwrap()", 0),
                (".unwrap_or(Ok(()))", 1),
                (".map_err(named).or(Ok(()))", 1),
                (".is_ok()", 1),
            ] {
                assert_eq!(in_function(&format!("{body}{after}")), found, "{body}{after}");
            }
        }
        // A returned error does not come to the method after the `match`.
        let returned = arms.replace("None => Err", "None => return Err");
        assert_ne!(returned, arms);
        assert_eq!(in_function(&format!("{returned}.unwrap_or(())")), 0);
    }

    #[test]
    fn the_text_that_a_method_of_the_file_gives_is_found() {
        let src = "impl Store {\n    fn location(&self) -> String {\n        self.0.to_string_lossy().into_owned()\n    }\n\
                   fn read(&self) -> Result<(), String> {\n        check_read(&self.location())\n    }\n}\n";
        assert_eq!(hits_in("crates/x/src/files.rs", src).iter().map(|h| h.line).collect::<Vec<_>>(), [6]);
        // The method gives the path, and one that takes more is another.
        let path = src.replace("String {\n        self.0.to_string_lossy().into_owned()", "&Path {\n        &self.0");
        assert!(path.contains("&Path {\n        &self.0"), "{path}");
        assert_eq!(hits_in("crates/x/src/files.rs", &path), []);
        let more = src.replace("location(&self)", "location(&self, short: bool)");
        assert_ne!(src, more);
        assert_eq!(hits_in("crates/x/src/files.rs", &more), []);
    }

    #[test]
    fn a_check_of_the_path_and_text_for_a_message_are_not_reported() {
        for body in [
            "    check_read(dir)",
            "    check_read(&dir.join(\"a\"))",
            "    check_read(text)",
            "    check_write(dir).map_err(|e| format!(\"{}: {e}\", dir.display()))",
            "    let file = dir.to_string_lossy();\n    check_read(dir).map_err(|e| named(e, &file))",
            // The name stands for the path again.
            "    let file = dir.to_string_lossy();\n    print(&file);\n    let file = dir.join(\"a\");\n    check_read(&file)",
            // What another function makes of the text is not known.
            "    check_read(&found(&dir.to_string_lossy()))",
            "    check_read(&root.join(dir.to_string_lossy().as_ref()))",
            // The other text has the name in literal braces, or gives the name to another value.
            "    let shown = dir.to_string_lossy();\n    print(&shown);\n    check_read(&format!(\"{{shown}}/{text}\"))",
            "    let shown = dir.to_string_lossy();\n    print(&shown);\n    check_read(&format!(\"{shown}/a.svg\", shown = text))",
            // A check of a name, and a function that looks up something else.
            "    check_name(&dir.to_string_lossy())",
            "    resolve(&dir.to_string_lossy())",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = "fn read(dir: &Path) -> Result<(), String> {\n    check_read(&dir.to_string_lossy())\n}\n";
        assert_eq!(hits_in("crates/x/src/files.rs", src).len(), 1);
        assert_eq!(hits_in("crates/x/src/tests.rs", src), []);
        assert_eq!(hits_in("crates/x/src/files.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_is_the_check_and_takes_a_reason() {
        let src = "fn read(dir: &Path) -> Result<(), String> {\n    let file = dir.to_string_lossy();\n    check_read(&file)\n}\n";
        let found = hits_in("crates/x/src/files.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert!(touches(&found[0], Some(&[2].into())), "the text of the path");
        assert!(!touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("lossy-check") && failed.contains("`check_read(&path)`"), "{failed}");
        let allowed = src.replace("    check_read", "    // test-lint: allow lossy-check the folder's name is fixed\n    check_read");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/x/src/files.rs", &allowed), []);
    }
}
