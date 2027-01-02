//! Engine code that ships and writes a file without looking whether that replaces an open drawing.
//!
//! A path from a command's params can be a link to the file of an open document. The writers of
//! `crates/engine/src/cmd/fileio/access.rs` follow it. `fileio::write_data_file` and
//! `fileio::DataFiles` refuse such a path for a file that holds something else than the drawing, and
//! `fileio::LossySource` does so for the files of an export.
//!
//! [`check`] looks for calls of [`WRITERS`] in the engine code that ships. A call is fine inside an
//! argument to `unconfined`, which writes the app's own folders. Every other call is in [`CHECKED`], with
//! what keeps the drawing there. The list only gets shorter: [`check`] fails for a call that is not on it,
//! and for a row that allows more calls than its function has.
//!
//! The rule reads the names in the code. It does not find a writer that is passed on as a value or
//! imported under another name, and `direct_files` finds the writes that go straight to the file system.

use std::collections::BTreeMap;
use std::path::Path;

use super::{
    File, MAX_FILE, cfg_requires_test, cfgs_at, in_regions, is_scanned, item_at, matching, parallel, read_small, skip_turbofish, skip_ws, words,
};

/// What a problem asks for.
const ADVICE: &str = "write a path from the params through `fileio::write_data_file`, or through `fileio::DataFiles` while the session \
                      changes, so that a link to an open drawing is refused. Write the app's own folders inside `file_access::unconfined`";

/// The file with [`CHECKED`].
const LIST: &str = "xtask/src/test_lint/drawing_write.rs";

/// The code the rule reads.
const ENGINE: &str = "crates/engine/src/";

/// The file that defines the writers.
const WRITERS_FILE: &str = "crates/engine/src/cmd/fileio/access.rs";

/// The functions that write a file at a path and do not look at the open documents.
const WRITERS: &[&str] = &["write_file", "write_file_leaving", "write_file_with", "write_or_return"];

/// The modules that a path to one of [`WRITERS`] ends with. A function of the same name in another
/// module is a different one.
const MODULES: &[&str] = &["access", "export_names", "fileio", "self", "super"];

/// The functions that call a writer: the file, the function, its number of calls, and what keeps the
/// drawing.
type Checked<'a> = (&'a str, &'a str, usize, &'a str);

/// The calls that are allowed. Lower a number when a call goes, and take a row off with its last call.
const CHECKED: &[Checked<'_>] = &[
    ("crates/engine/src/cmd/cutjob.rs", "export_program", 1, "`check_kept` looks at the path right before"),
    ("crates/engine/src/cmd/fileio/action_batch.rs", "create", 1, "the log's path is compared with the open documents before"),
    ("crates/engine/src/cmd/fileio/action_batch.rs", "finish", 1, "`check_unchanged` finds that the log is still the file it made"),
    ("crates/engine/src/cmd/fileio/data_file.rs", "write", 1, "the writer of data files, which refuses the path before"),
    ("crates/engine/src/cmd/fileio/export.rs", "write_native", 1, "`write_native_with` gets the check"),
    ("crates/engine/src/cmd/fileio/export_names.rs", "write_kept_or_return", 1, "the `LossySource` is checked before"),
    ("crates/engine/src/cmd/fileio/export_names.rs", "write_or_return", 1, "a writer itself: its callers are read"),
    ("crates/engine/src/cmd/fileio/own_file.rs", "write_atomic", 1, "`may_replace` compares the version of the own file right before"),
    ("crates/engine/src/cmd/package.rs", "package", 1, "`PackageDestinations` keeps the files of the package apart from the drawing"),
    ("crates/engine/src/font_export.rs", "write", 1, "`Destination::check` looks at the path right before"),
];

/// Fails when shipped engine code writes a file in a way that [`CHECKED`] does not allow. `files` are the
/// files of the repository. The list is about the repository that has it, so the check passes in one
/// without it, such as the repository of a test.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    if !files.iter().any(|path| path == LIST) {
        return Ok(());
    }
    let mut texts = vec![];
    for path in files.iter().filter(|path| is_scanned(path) && path.starts_with(ENGINE) && *path != WRITERS_FILE) {
        let text = read_small(root, path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        texts.push((path.as_str(), text));
    }
    let problems = problems(&texts, CHECKED);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

fn problems(texts: &[(&str, String)], checked: &[Checked<'_>]) -> Vec<String> {
    let calls = parallel::map(
        texts,
        |(path, text)| {
            if WRITERS.iter().any(|name| text.contains(name)) { writes(&File::new(path, text)) } else { BTreeMap::new() }
        },
    );
    let found: BTreeMap<&str, _> = texts.iter().map(|&(path, _)| path).zip(calls).collect();
    let allowed: BTreeMap<(&str, &str), usize> = checked.iter().map(|&(path, function, count, _)| ((path, function), count)).collect();
    let mut problems = vec![];
    for (path, functions) in &found {
        for (function, lines) in functions {
            let allowed = allowed.get(&(*path, function.as_str())).copied().unwrap_or(0);
            if lines.len() > allowed {
                let at = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
                problems.push(format!(
                    "{path}: `{function}` writes files that may be an open drawing: {}, {allowed} allowed (lines {at}): {ADVICE}",
                    lines.len()
                ));
            }
        }
    }
    for ((path, function), allowed) in allowed {
        let left = found.get(path).and_then(|functions| functions.get(function)).map_or(0, Vec::len);
        if left == 0 {
            problems.push(format!("{path}: `{function}` calls no writer: take it off `CHECKED` in {LIST}"));
        } else if left < allowed {
            problems.push(format!("{path}: writes in `{function}`: lower {allowed} to {left} in `CHECKED` in {LIST}"));
        }
    }
    problems
}

/// The lines of the calls of [`WRITERS`] outside `unconfined`, by the name of the function around them.
/// The name is empty for a call outside of functions.
fn writes(file: &File) -> BTreeMap<String, Vec<usize>> {
    let m = &file.m;
    let functions: Vec<_> = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at)).collect();
    let own: Vec<(usize, usize)> = called(m, "unconfined").filter_map(|(_, open)| Some((open, matching(m, open)?))).collect();
    let mut places: Vec<usize> = WRITERS.iter().flat_map(|name| called(m, name)).map(|(at, _)| at).filter(|&at| is_writer(m, at)).collect();
    places.sort_unstable();
    let mut found = BTreeMap::<String, Vec<usize>>::new();
    for at in places.into_iter().filter(|&at| ships(file, at) && !in_regions(&own, at)) {
        let around = functions.iter().filter(|&&(_, _, open, close)| open < at && at < close).min_by_key(|&&(_, _, open, close)| close - open);
        let name = around.map_or(&b""[..], |&(name, ..)| name);
        found.entry(String::from_utf8_lossy(name).into_owned()).or_default().push(file.lines.of(at));
    }
    found
}

/// Whether the place is in code that ships.
fn ships(file: &File, at: usize) -> bool {
    !in_regions(&file.regions, at) && !cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| cfg_requires_test(pred.as_bytes()))
}

/// Whether the name at `at` stands alone or after one of [`MODULES`]: not a method, and not a function of
/// another module.
fn is_writer(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    match before.strip_suffix(b"::") {
        Some(path) => {
            let end = path.trim_ascii_end().len();
            MODULES.iter().any(|module| !words(m, module.as_bytes(), end.saturating_sub(module.len()), end).is_empty())
        }
        None => !before.ends_with(b"."),
    }
}

/// The places where a function is called by `name`, each with the opening parenthesis.
fn called<'a>(m: &'a [u8], name: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    let is_call = |at: usize| {
        let end = m[..at].trim_ascii_end().len();
        words(m, b"fn", end.saturating_sub("fn".len()), end).is_empty()
    };
    words(m, name.as_bytes(), 0, m.len()).into_iter().filter(move |&at| is_call(at)).filter_map(move |at| {
        let open = skip_ws(m, skip_turbofish(m, skip_ws(m, at + name.len())));
        (m.get(open) == Some(&b'(')).then_some((at, open))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "crates/engine/src/cmd/presets.rs";

    fn found(src: &str) -> Vec<(String, Vec<usize>)> {
        writes(&File::new(PATH, src)).into_iter().collect()
    }

    fn in_function(body: &str) -> usize {
        found(&format!("fn export(s: &Session, path: &str) {{\n    {body}\n}}\n")).iter().map(|(_, lines)| lines.len()).sum()
    }

    #[test]
    fn a_write_is_found_however_the_function_is_named() {
        for body in [
            "write_file(path, b\"x\")?;",
            "fileio::write_file(path, b\"x\")?;",
            "super::fileio::write_file_with(path, &mut |w| w.write_all(b\"x\"))?;",
            "super::super::write_file(path, b\"x\")?;",
            "fileio :: write_or_return (Some(path), b\"x\", json!({}))",
            "fileio::write_file_leaving(path, b\"x\")",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
    }

    #[test]
    fn other_functions_and_the_folders_of_the_app_are_left_out() {
        for body in [
            "fileio::write_data_file(s, path, b\"x\", C)?;",
            "mojikumi_file::write_file(sets)?;",
            "package.write_file(path)?;",
            "file_access::unconfined(|| fileio::create_dir(dir).and_then(|()| fileio::write_file(path, b\"x\")))?;",
            "// write_file(path, b\"x\")",
            "let text = \"write_file(path)\";",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
        assert_eq!(found("fn write_file(path: &str) {}\n"), []);
    }

    #[test]
    fn test_code_writes_as_it_likes() {
        assert_eq!(found("#[cfg(test)]\nmod tests {\n    fn put() { write_file(\"a\", b\"x\"); }\n}\n"), []);
        assert_eq!(found("fn put() { write_file(\"a\", b\"x\"); }\n"), [("put".to_owned(), vec![1])]);
    }

    #[test]
    fn the_calls_on_the_list_only_get_fewer() {
        let two = [(PATH, "fn export() {\n    write_file(a, b);\n    write_file(c, d);\n}\n".to_owned())];
        let rows = |count| [(PATH, "export", count, "a check")];
        assert_eq!(problems(&two, &rows(2)), Vec::<String>::new());
        assert!(problems(&two, &rows(1))[0].contains("2, 1 allowed (lines 2, 3)"));
        assert!(problems(&two, &rows(3))[0].contains("lower 3 to 2"));
        let none = [(PATH, "fn export() {}\n".to_owned())];
        assert!(problems(&none, &rows(1))[0].contains("take it off `CHECKED`"));
        assert!(problems(&[], &rows(1))[0].contains("take it off `CHECKED`"));
    }

    #[test]
    fn the_list_applies_only_to_the_repository_that_has_it() {
        let dir = std::env::temp_dir().join(format!("vc-drawing-write-{}", std::process::id()));
        let missing = PATH.to_owned();
        assert_eq!(check(&dir, std::slice::from_ref(&missing)), Ok(()));
        let error = check(&dir, &[missing, LIST.to_owned()]).unwrap_err();
        assert!(error.contains(PATH) && error.contains("cannot be read"), "{error}");
    }

    #[test]
    fn a_function_has_one_row() {
        let mut rows: Vec<_> = CHECKED.iter().map(|&(path, function, ..)| (path, function)).collect();
        rows.sort_unstable();
        rows.dedup();
        assert_eq!(rows.len(), CHECKED.len());
    }
}
