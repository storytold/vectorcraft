//! The `lossy-check` rule: a check of a path that is given the text of the path.
//!
//! `to_string_lossy()` and `display()` write `U+FFFD` for each part of a name that is not valid Unicode, so
//! the text names another file, most often one that is not there. A check of that text is not about the file
//! that the path opens.
//!
//! In code that ships, the rule reports a call of one of [`CHECKS`] that is given such text: in the call,
//! through the locals that hold it, or from a function or a closure of the file whose body is one
//! expression. It also reports a `format!` with the text of a path among its values.
//!
//! It does not find text that comes from a field, a parameter, an `if`, a `match`, another file, a method
//! that returns it (`store.location()`) or a method that is passed as a value (`map(Path::to_string_lossy)`).
//! The checks take every `AsRef<Path>`, which the `Cow<str>` of `to_string_lossy` is not, so a call with that
//! value does not compile. The rule is for the texts that do.

use super::flow::{Callable, KEYWORDS, Source, Span, arguments, bare, callables, called, source, value_of, whole_call};
use super::loops::shipped;
use super::random_source::captured;
use super::{File, Hit, Rule, calls_at, contains, is_assignment, matching, name_at, skip_ws, split_args};

/// The functions that check whether a path may be read or written. `resolve`, which finds the place that a
/// path leads to, counts as `file_access::resolve`: other code has functions of that name.
const CHECKS: [&str; 8] =
    ["check_read", "check_resolved", "check_write", "check_write_unguarded", "check_write_unrecorded", "may_read", "may_write", "may_write_file"];

/// The methods that give the text of a path, also of one that is not valid Unicode.
const TEXT_OF_PATH: [&str; 2] = ["to_string_lossy", "display"];

/// The methods that give the same text as another type.
const SAME_TEXT: [&str; 6] = [".as_ref()", ".as_str()", ".clone()", ".into_owned()", ".to_owned()", ".to_string()"];

/// How many locals and functions the text is followed through.
const STEPS: usize = 4;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let names = |list: &[&str]| list.iter().any(|name| contains(&file.m, name.as_bytes()));
    if !names(&TEXT_OF_PATH) || !(names(&CHECKS) || contains(&file.m, b"file_access::resolve")) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let code = Code { file, all: callables(&m), m: &m };
    let is_check = |at: usize, name: &str| CHECKS.contains(&name) || name == "resolve" && m[..at].ends_with(b"file_access::");
    let mut hits = vec![];
    for (at, name, _) in calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, _)| is_check(*at, name)) {
        let Some(made) = arguments(&m, at).into_iter().find_map(|argument| code.text_behind(argument, STEPS)) else { continue };
        let note = format!("`{name}` is given the text of a path, which names another file when the path is not valid Unicode");
        let mut hit = file.hit(at, Rule::LossyCheck, "", note);
        hit.gates.extend(made.into_iter().flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to.saturating_sub(1))));
        hits.push(hit);
    }
    hits
}

/// The code that ships, with what the rule looks up in it.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
}

impl Code<'_> {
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
            let (at, name) = whole_call(m, (from, to))?;
            called(self.file, &self.all, &name, at).into_iter().filter_map(|own| value_of(m, &self.all[own])).collect()
        };
        let mut found = behind.into_iter().find_map(|behind| self.text_behind(behind, steps))?;
        found.push((from, to));
        Some(found)
    }

    /// The value of the local that `name` is at `at`.
    fn local(&self, name: &[u8], at: usize) -> Option<Span> {
        let name = std::str::from_utf8(name).ok().filter(|name| !KEYWORDS.contains(name))?;
        let Source::Let(value) = source(self.m, &self.all, name, at)? else { return None };
        Some(value)
    }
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
    fn a_check_of_the_path_and_text_for_a_message_are_not_reported() {
        for body in [
            "    check_read(dir)",
            "    check_read(&dir.join(\"a\"))",
            "    check_read(text)",
            "    dir.to_str().map_or(Ok(()), |text| check_read(text))",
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
