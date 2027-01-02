//! The `unmade-folder` rule: a test that saves a file in a folder that nothing made.
//!
//! ```text
//! let dir = Folder::new("relink-ahead");
//! save(&mut s, &dir.file("doc/art.vectorcraft"));
//! ```
//!
//! The test folder is empty and has no `doc`, so the save fails with "No such file or directory".
//!
//! In a test, the rule reads the paths that `std::fs::write`, `File::create`, a `save(session, path)` and the
//! commands of [`SAVES`] write to. It reports one that names a folder in a test folder that the test made
//! itself (`dir.file("doc/art.vectorcraft")`, `dir.join("doc/art.vectorcraft")`), when no text of the test
//! before it names that folder. It takes the folder as made when the test gave the whole test folder to
//! another function, or made a folder whose path could be in it but is not one text
//! (`dir.join("doc").join("links")`).
//!
//! A function of the file named `save` that makes the folders of its path is not reported. The rule does not
//! see into one of another file. It does not read the saves in a `Folder` that the file defines or gets
//! from an `include!`, whose `new` can make folders in it.

use std::cell::OnceCell;

use super::flow::{
    Callable, Source, Span, always_runs, arguments, binding, callables, changed_by_loop, lent, path_start, plain_let, receiver, unborrowed, writes,
};
use super::loops::constant;
use super::missing_param::{import_at, import_leaves};
use super::{
    File, Hit, Rule, TestFn, block_close, calls_at, contains, is_assignment, is_ident, literals_in, norm, skip_ws, statement_end, unescape, words,
};

/// The commands that write the document to their `path`.
const SAVES: &[&str] = &["document.save", "file.save", "file.saveAs", "file.saveAsTemplate", "file.saveCopy"];

/// The calls that make an empty folder for a test, as they end in the code.
const FRESH: &[&str] = &["Folder::new", "TempDir::new", "temp_dir", "tempdir"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    if file.tests.is_empty() || !FRESH.iter().any(|name| contains(m, name.as_bytes())) {
        return vec![];
    }
    let makes = |name: &str| callables(m).iter().any(|f| f.name == name && !words(m, b"create_dir_all", f.body.0, f.body.1).is_empty());
    let own_save_makes = contains(m, b"fn save") && makes("save");
    // Only a test folder whose tag is a local needs them.
    let all = OnceCell::new();
    file.tests.iter().flat_map(|t| test_hits(file, &all, t, own_save_makes)).collect()
}

fn test_hits(file: &File, all: &OnceCell<Vec<Callable>>, t: &TestFn, own_save_makes: bool) -> Vec<Hit> {
    let m = &file.exec;
    // A `Folder` that the file defines, or takes from an `include!`, can make folders in itself.
    let own_folder = contains(m, b"struct Folder") || contains(m, b"include!");
    let mut fresh = fresh_folders(file, all, t);
    fresh.retain(|folder| !(own_folder && folder.made.ends_with("Folder::new")));
    if fresh.is_empty() {
        return vec![];
    }
    let calls = calls_at(m, t.open, t.close);
    let mut hits = vec![];
    for (at, name, method) in &calls {
        let Some((from, to)) = written_path(file, *at, name, *method).filter(|_| name != "save" || !own_save_makes) else { continue };
        for (part, _, _) in calls_at(m, from, to).into_iter().filter(|(_, name, method)| *method && matches!(name.as_str(), "file" | "join")) {
            let (start, end) = receiver(m, part);
            let base = norm(&m[start..end]);
            let base = base.strip_suffix(".path()").unwrap_or(&base);
            let Some(own) = named_at(&fresh, base, *at) else { continue };
            let [(text, text_end)] = arguments(m, part)[..] else { continue };
            let Some(path) = literal(file, text, text_end).filter(|path| !path.starts_with('/')) else { continue };
            // The way to `doc/../art.txt` goes through `doc`. After the `..` it can be in another folder.
            let folders = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            let folder = plain_path(&folders.split('/').take_while(|part| *part != "..").collect::<Vec<_>>().join("/"));
            // The test folder itself is there.
            if !folder.is_empty() && !can_be_made(file, &calls, &fresh, own, *at, &folder) {
                hits.push(file.hit(part, Rule::UnmadeFolder, &t.name, format!("nothing makes the folder `{folder}` in the test folder `{base}`")));
            }
        }
    }
    hits
}

/// A local of a test that holds a folder made by one of [`FRESH`].
struct Fresh {
    name: String,
    /// The path of the call that made it.
    made: String,
    /// Where its `let` ends, and where the block around it does.
    scope: (usize, usize),
    /// What `temp_dir` got, as [`tag_of`] tells it from another value. A later call in the process with the same tag
    /// gives the same folder, with what is in it.
    tag: Option<String>,
}

impl Fresh {
    /// Whether the two are one folder.
    fn is(&self, other: &Self) -> bool {
        self.scope == other.scope || self.tag.is_some() && self.tag == other.tag
    }
}

/// The last folder of the name that is bound before `at`, in a block that is still open there.
fn named_at<'a>(fresh: &'a [Fresh], name: &str, at: usize) -> Option<&'a Fresh> {
    fresh.iter().rfind(|folder| folder.name == name && folder.scope.0 < at && at < folder.scope.1)
}

/// The path without its empty parts and those that are `.`.
fn plain_path(path: &str) -> String {
    path.split('/').filter(|part| !matches!(*part, "" | ".")).collect::<Vec<_>>().join("/")
}

/// The locals of the test that hold a folder made by one of [`FRESH`].
fn fresh_folders(file: &File, all: &OnceCell<Vec<Callable>>, t: &TestFn) -> Vec<Fresh> {
    let m = &file.exec;
    let mut found = vec![];
    for (at, (name, (from, to))) in words(m, b"let", t.open, t.close).into_iter().filter_map(|at| Some((at, plain_let(m, at)?))) {
        let calls = calls_at(m, from, to);
        // The folder itself, and not a part of it: `Folder::new("x").file("doc")`.
        if calls.iter().any(|(_, name, _)| matches!(name.as_str(), "file" | "join")) {
            continue;
        }
        // The system's temporary folder is shared. The testkit's `temp_dir` takes a name.
        let mut paths = calls
            .iter()
            .filter(|(at, name, method)| !method && (name != "temp_dir" || !arguments(m, *at).is_empty()))
            .map(|(at, name, _)| (*at, norm(&m[path_start(m, *at)..*at]) + name));
        if let Some((call, made)) = paths.find(|(_, path)| FRESH.iter().any(|fresh| path.ends_with(fresh))) {
            let tag = arguments(m, call).first().copied().filter(|_| made.ends_with("temp_dir"));
            let tag = tag.and_then(|tag| tag_of(file, all, tag));
            found.push(Fresh { name, made, scope: (to, block_close(m, at)), tag });
        }
    }
    found
}

/// What tells the tag `m[from..to]` from one with another value: the text of a literal, also one that a local holds, the
/// name of a constant, or a local with the last place that gives it a value or can change it. Another expression stands for
/// itself as it is written, and a name that nothing in the test binds for what an import names with it.
fn tag_of(file: &File, all: &OnceCell<Vec<Callable>>, (from, to): Span) -> Option<String> {
    let m = &file.exec;
    let of_text = |(from, to): Span| literal(file, from, to).map(|text| format!("{text:?}"));
    if let Some(text) = of_text((from, to)) {
        return Some(text);
    }
    let (start, end) = unborrowed(m, (from, to));
    let name = String::from_utf8_lossy(&m[start..end]);
    if constant(&name) || name.is_empty() || !name.bytes().all(is_ident) {
        // With the spaces in a text.
        return Some(String::from_utf8_lossy(file.src[start..end].trim_ascii()).into_owned());
    }
    let all = all.get_or_init(|| callables(m));
    let Some((bound, source)) = binding(m, all, &name, start) else {
        let leaves: Vec<(usize, String)> = import_leaves(m).collect();
        return Some(import_at(m, &leaves, &name, start).map_or_else(|| name.into_owned(), |(_, path)| path));
    };
    // `retag(&mut tag)` and `tag.clone_from(&other)` can give it a text that the code here does not show.
    let lent = lent(m, all, &name, (bound, start)).last();
    let write = writes(m, all, &name, (bound, start)).last().filter(|&(at, _)| lent.is_none_or(|lent| lent < at));
    let (at, value) = match (write, source) {
        // Neither do `tag += "b"`, `(tag, n) = …` and `if first { tag = "b"; }`.
        (Some((at, equals)), _) => {
            let is_plain = equals == skip_ws(m, at + name.len()) && is_assignment(m, equals);
            (at, (is_plain && always_runs(m, all, at, start)).then(|| (equals + 1, statement_end(m, equals))))
        }
        (None, Some(Source::Let(value))) if lent.is_none() => (bound, Some(value)),
        _ => (lent.unwrap_or(bound), None),
    };
    // From its second turn on, a loop can have the value of a write after this call.
    if let Some(turn) = changed_by_loop(m, all, &name, (bound, at), start) {
        return Some(format!("{name}@{at}@{turn}"));
    }
    value.and_then(of_text).or_else(|| Some(format!("{name}@{at}")))
}

/// The path that the call of `name` at `at` writes a file to.
fn written_path(file: &File, at: usize, name: &str, method: bool) -> Option<(usize, usize)> {
    let m = &file.exec;
    let args = arguments(m, at);
    let path = norm(&m[path_start(m, at)..at]);
    match (name, method) {
        ("write", false) if path.ends_with("fs::") => args.first().copied(),
        ("create", false) if path.ends_with("File::") => args.first().copied(),
        ("save", false) if args.len() == 2 && path.is_empty() => args.last().copied(),
        ("execute" | "run", true) => {
            let &[(from, to), params, ..] = args.as_slice() else { return None };
            SAVES.contains(&literal(file, from, to)?.as_str()).then_some(params)
        }
        _ => None,
    }
}

/// The text of the string literal that `from..to` holds alone, borrowed or not.
fn literal(file: &File, from: usize, to: usize) -> Option<String> {
    if norm(&file.exec[from..to]).trim_start_matches('&') != "\"\"" {
        return None;
    }
    literals_in(file.src, &file.exec, from, to).first().map(|text| unescape(&String::from_utf8_lossy(text)))
}

/// Whether the code before `to` can have made `folder` in the test folder `own`: it names the folder or a path in it,
/// it gives the test folder to a function, or it makes a folder whose path could be in it.
fn can_be_made(file: &File, calls: &[(usize, String, bool)], fresh: &[Fresh], own: &Fresh, to: usize, folder: &str) -> bool {
    let m = &file.exec;
    let from = fresh.iter().find(|other| other.is(own)).map_or(own.scope.0, |first| first.scope.0);
    let named = |from, to| {
        literals_in(file.src, m, from, to).iter().any(|text| {
            let text = plain_path(&String::from_utf8_lossy(text));
            text.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    // The local that a path starts with, and the rest of the path.
    let split = |path: &str| {
        let end = path.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(path.len());
        (path[..end].to_owned(), path[end..].to_owned())
    };
    let is_own = |name: &str, at: usize| named_at(fresh, name, at).map_or(name == own.name, |folder| folder.is(own));
    let is_base = |arg: &str, at: usize| {
        let (root, rest) = split(arg.trim_start_matches('&'));
        is_own(&root, at) && matches!(rest.as_str(), "" | ".path()" | ".clone()" | ".to_path_buf()" | ".as_path()")
    };
    let mut text_from = from;
    for (at, name, _) in calls.iter().filter(|(at, _, _)| (from..to).contains(at)) {
        if *at < text_from {
            continue;
        }
        let args = arguments(m, *at);
        if name.starts_with("create_dir")
            && let Some(&span) = args.first()
        {
            let (start, end) = unborrowed(m, span);
            let (root, rest) = split(&norm(&m[start..end]));
            if !is_own(&root, *at) && named_at(fresh, &root, *at).is_some() {
                // Even a matching folder name inside this path belongs to the other test folder.
                if named(text_from, start) {
                    return true;
                }
                text_from = end;
                continue;
            }
            let part = rest.strip_prefix(".path()").unwrap_or(&rest);
            if !is_own(&root, *at) || !matches!(part, ".file(\"\")" | ".join(\"\")") {
                return true;
            }
        } else if args.iter().any(|&(from, to)| is_base(&norm(&m[from..to]), *at)) {
            return true;
        }
    }
    named(text_from, to)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unmade-folder").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_file_in_a_folder_that_nothing_made_is_reported() {
        for body in [
            "let dir = Folder::new(\"ahead\");\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nwrite(&dir.file(\"new/blue.png\"), &blue);\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = vectorcraft_testkit::TempDir::new(\"ahead\");\nstd::fs::write(dir.join(\"a/b/c.txt\"), b\"c\").unwrap();",
            "let dir = vectorcraft_testkit::temp_dir(\"ahead\");\nlet f = std::fs::File::create(dir.join(\"a/b.txt\")).unwrap();",
            "let dir = Folder::new(\"ahead\");\ns.execute(\"document.save\", &json!({\"path\": dir.file(\"doc/art.vectorcraft\")})).unwrap();",
            "let dir = Folder::new(\"ahead\");\napp.run(\"file.saveAs\", json!({\"path\": dir.file(\"doc/art.vectorcraft\")})).unwrap();",
            "let dir = Folder::new(\"ahead\");\napp.run(\"file.saveAsTemplate\", json!({\"path\": dir.file(\"doc/art.ait\")})).unwrap();",
            "let dir = tempfile::tempdir().unwrap();\nstd::fs::write(dir.path().join(\"a/b.txt\"), b\"b\").unwrap();",
            // A folder beside it.
            "let dir = Folder::new(\"ahead\");\nstd::fs::create_dir(dir.file(\"docs\")).unwrap();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nlet other = Folder::new(\"behind\");\nstd::fs::create_dir(other.file(\"links\")).unwrap();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nlet other = tempfile::tempdir().unwrap();\nstd::fs::create_dir_all(other.path().join(\"doc/links\")).unwrap();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_folder_that_can_be_there_is_not_reported() {
        for body in [
            "let dir = Folder::new(\"ahead\");\nstd::fs::create_dir(dir.file(\"doc\")).unwrap();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nwrite(&dir.file(\"doc/a.png\"), &blue);\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nstd::fs::create_dir_all(dir.file(\"doc/links\")).unwrap();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nfolders(&dir);\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = Folder::new(\"ahead\");\nfor sub in SUBS {\n    std::fs::create_dir(dir.file(sub)).unwrap();\n}\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            "let dir = TempDir::new(\"ahead\");\nstd::fs::create_dir_all(dir.join(\"a\").join(\"b\")).unwrap();\nstd::fs::write(dir.join(\"a/b/c.txt\"), b\"c\").unwrap();",
            "let dir = TempDir::new(\"ahead\");\nlet a = dir.join(\"a\");\nstd::fs::create_dir_all(a.join(\"b\")).unwrap();\nstd::fs::write(dir.join(\"a/b/c.txt\"), b\"c\").unwrap();",
            "let dir = Folder::new(\"ahead\");\nsave(&mut s, &dir.file(\"art.vectorcraft\"));",
            "let dir = std::env::temp_dir();\nstd::fs::write(dir.join(\"a/b.txt\"), b\"b\").unwrap();",
            "let dir = env::temp_dir();\nstd::fs::write(dir.join(\"a/b.txt\"), b\"b\").unwrap();",
            "let dir = temp_dir();\nstd::fs::write(dir.join(\"a/b.txt\"), b\"b\").unwrap();",
            // A fixture that can hold the folder.
            "let (dir, app) = opened();\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));",
            // A path that is only read, and a helper that can make the folder.
            "let dir = Folder::new(\"ahead\");\nassert!(!dir.file(\"doc/art.vectorcraft\").exists());",
            "let dir = Folder::new(\"ahead\");\nwrite(&dir.file(\"doc/a.png\"), &blue);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    const SRC: &str = "#[test]\nfn t() {\n    let dir = Folder::new(\"ahead\");\n    save(&mut s, &dir.file(\"doc/art.vectorcraft\"));\n}\n";

    #[test]
    fn a_save_of_the_file_that_makes_the_folders_is_not_reported() {
        let save = |body: &str| format!("fn save(s: &mut Session, path: &Path) {{\n{body}    s.save(path).unwrap();\n}}\n\n{SRC}");
        assert_eq!(hits(&save("")).len(), 1);
        assert_eq!(hits(&save("    std::fs::create_dir_all(path.parent().unwrap()).unwrap();\n")), []);
    }

    #[test]
    fn a_folder_type_of_the_file_is_not_read() {
        for own in ["struct Folder(PathBuf);\n\n", "include!(\"../support/folder.rs\");\n\n"] {
            assert_eq!(hits(&format!("{own}{SRC}")), [], "{own}");
            assert_eq!(hits(&format!("{own}{}", SRC.replace("Folder::new", "TempDir::new"))).len(), 1, "{own}");
        }
    }

    /// A folder of the same name that was made again is empty again.
    #[test]
    fn the_last_folder_of_a_name_counts() {
        let made = "let dir = Folder::new(\"a\");\nwrite(&dir.file(\"doc/a.png\"), &blue);\nlet dir = Folder::new(\"b\");\n";
        assert_eq!(in_test(&format!("{made}save(&mut s, &dir.file(\"doc/art.vectorcraft\"));")), 1);
        assert_eq!(in_test(&format!("{made}write(&dir.file(\"doc/a.png\"), &blue);\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));")), 0);
        // One in a block that has ended is another folder.
        let inner = "let dir = Folder::new(\"a\");\nMADE{\n    let dir = Folder::new(\"b\");\n    other(1);\n}\nsave(&mut s, &dir.file(\"doc/art.vectorcraft\"));";
        assert_eq!(in_test(&inner.replace("MADE", "write(&dir.file(\"doc/a.png\"), &blue);\n")), 0);
        assert_eq!(in_test(&inner.replace("MADE", "")), 1);
    }

    /// The `temp_dir` of the testkit gives one folder for one tag.
    #[test]
    fn a_folder_with_the_same_tag_keeps_what_is_in_it() {
        for (first, second, count) in [("\"a\"", "\"a\"", 0), ("TAG", "TAG", 0), ("\"a\"", "\"b\"", 1), ("\"a b\"", "\"ab\"", 1)] {
            for name in ["dir", "again"] {
                let body = format!(
                    "let dir = temp_dir({first});\nstd::fs::create_dir(dir.join(\"doc\")).unwrap();\nlet {name} = temp_dir({second});\n\
                     std::fs::write({name}.join(\"doc/a.txt\"), b\"a\").unwrap();"
                );
                assert_eq!(in_test(&body), count, "{body}");
            }
        }
    }

    /// Two tags are the same when their values are, whatever their names.
    #[test]
    fn a_tag_in_a_local_is_read_by_its_value() {
        for (before, first, between, second, count) in [
            ("let tag = \"a\";", "tag", "", "tag", 0),
            ("let tag = \"a\";", "tag", "", "&tag", 0),
            ("let tag = \"a\";", "tag", "", "\"a\"", 0),
            ("let (one, two) = (1, 2); let tag = name();", "tag", "", "tag", 0),
            ("let one = \"a\"; let two = \"a\";", "one", "", "two", 0),
            ("", "&name(1)", "", "&name(1)", 0),
            ("let mut tag = \"a\"; tag = \"b\";", "tag", "", "tag", 0),
            ("let mut tag = name(); tag = other();", "tag", "", "tag", 0),
            ("let mut tag = \"a\";", "tag", "tag = \"a\";", "tag", 0),
            // Another local of the name gets a value between the two.
            ("let mut tag = \"a\"; tag = \"b\";", "tag", "{ let mut tag = \"x\"; tag = \"y\"; }", "tag", 0),
            ("let mut tag = String::from(\"a\"); tag += \"b\";", "&tag", "", "&tag", 0),
            ("let mut tag = String::from(\"a\"); tag += \"b\";", "&tag", "tag += \"c\";", "&tag", 1),
            ("let mut tag = \"a\"; (tag, _) = next();", "tag", "(tag, _) = next();", "tag", 1),
            ("let mut tag = \"a\"; tag = \"b\";", "tag", "tag = \"c\";", "tag", 1),
            ("let tag = \"a\";", "tag", "let tag = \"b\";", "tag", 1),
            ("let tag = name();", "tag", "let tag = name();", "tag", 1),
            ("let mut tag = \"a\";", "tag", "tag = \"b\";", "tag", 1),
            ("let one = \"a\"; let two = \"b\";", "one", "", "two", 1),
            // A write that the code can leave out does not tell the value.
            ("let mut tag = \"a\";", "\"b\"", "if other { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "if other { note(); } else { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "match other { 1 => tag = \"b\", _ => {} }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in rows { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "while other() { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "'set: { if other { break 'set; } tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "rows.iter().for_each(|_| tag = \"b\");", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = other() && { tag = \"b\"; true };", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = true || { tag = \"b\"; true };", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = other() && note(1, { tag = \"b\"; true });", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = { tag = \"b\"; true } && other();", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "let _ = (other() && known, { tag = \"b\"; true });", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "let _ = other() && known; { tag = \"b\"; }", "tag", 0),
            // A block before the operand is one too, and a statement with a block is none.
            ("let mut tag = \"a\";", "\"b\"", "let _ = other() && { true } == { tag = \"b\"; true };", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = other() && if known { true } else { false } == { tag = \"b\"; true };", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "let _ = { other() && known } == { tag = \"b\"; true };", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "if other() && known { note(); } { tag = \"b\"; }", "tag", 0),
            // A name from outside the test stands for one value.
            ("use tags::TAG as tag;", "tag", "", "tag", 0),
            ("use tags::TAG as tag;", "tag", "", "tags::TAG", 0),
            ("", "tag", "", "tag", 0),
            ("use tags::{ONE as one, TWO as two};", "one", "", "two", 1),
            ("use tags::TAG as tag;", "tag", "let tag = name();", "tag", 1),
            // A loop over a written list that can have no item, and one that has some.
            ("let mut tag = \"a\";", "\"b\"", "for _ in [1].iter().take(0) { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in &[1, 2][..0] { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [0u8; 0] { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [0u8; COUNT] { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [] as [u8; 0] { tag = \"b\"; }", "tag", 1),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [1, 2].iter().take(1) { tag = \"b\"; }", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [0u8; 2] { tag = \"b\"; }", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [1, 2].iter().rev().map(|n| n.pow(2)) { tag = \"b\"; }", "tag", 0),
            ("let mut tag = \"a\"; if other { tag = \"b\"; }", "tag", "", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "if other { tag = \"c\"; } tag = \"b\";", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "{ tag = \"b\"; }", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "{ loop { break; } tag = \"b\"; }", "tag", 0),
            ("let mut tag = \"a\";", "\"b\"", "for _ in [1, 2] { tag = \"b\"; }", "tag", 0),
            // What gets a `&mut` can change the value.
            ("let mut tag = \"a\";", "tag", "retag(&mut tag);", "tag", 1),
            ("let mut tag = \"a\";", "\"a\"", "retag(&mut tag);", "tag", 1),
            ("let mut tag = \"a\"; tag = \"b\";", "\"b\"", "retag(& mut (tag));", "tag", 1),
            ("let mut tag = \"a\";", "\"a\"", "let held = &mut tag; *held = \"b\";", "tag", 1),
            // So can a method or a `write!` that borrows it without a `&mut` in the code.
            ("let mut tag = \"a\";", "\"a\"", "tag.clone_from(&\"b\");", "tag", 1),
            ("let mut tag = String::from(\"a\");", "&tag", "tag.push_str(\"b\");", "&tag", 1),
            ("let mut tag = String::from(\"a\");", "&tag", "write!(tag, \"b\").unwrap();", "&tag", 1),
            ("let mut tag = \"a\"; tag.clone_from(&\"b\");", "tag", "", "tag", 0),
            ("let mut tag = \"a\";", "\"a\"", "note(tag.len()); write!(out, \"{}\", tag).unwrap();", "tag", 0),
            ("let mut tag = \"a\";", "\"a\"", "other.tag.push_str(\"b\"); tag.to_owned().push_str(\"b\");", "tag", 0),
            ("let mut tag = \"a\"; retag(&mut tag);", "tag", "", "tag", 0),
            ("let mut tag = \"a\"; retag(&mut tag);", "\"b\"", "tag = \"b\";", "tag", 0),
            ("let mut tag = \"a\";", "\"a\"", "read(&tag); { let mut tag = \"x\"; retag(&mut tag); }", "tag", 0),
        ] {
            let body = format!(
                "{before}\nlet dir = temp_dir({first});\nstd::fs::create_dir(dir.join(\"doc\")).unwrap();\n{between}\nlet dir = temp_dir({second});\n\
                 std::fs::write(dir.join(\"doc/a.txt\"), b\"a\").unwrap();"
            );
            assert_eq!(in_test(&body), count, "{body}");
        }
        let looped = "for tag in TAGS {\nlet dir = temp_dir(tag);\nstd::fs::create_dir(dir.join(\"doc\")).unwrap();\nlet dir = temp_dir(tag);\n\
                      std::fs::write(dir.join(\"doc/a.txt\"), b\"a\").unwrap();\n}";
        assert_eq!(in_test(looped), 0);
    }

    /// A loop changes the tag after the call, so that the next turn has another folder.
    #[test]
    fn a_tag_that_a_loop_changes_is_another_one_in_the_next_turn() {
        for (before, first, head, after, count) in [
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..2 {", "tag = \"b\";", 1),
            ("let mut tag = name(); tag = \"a\";", "\"a\"", "for _ in 0..2 {", "tag = \"b\";", 1),
            ("let mut tag = \"a\";", "\"a\"", "while other() {", "if known { tag = \"b\"; }", 1),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "retag(&mut tag);", 1),
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..2 {", "tag.clone_from(&\"b\");", 1),
            ("let mut tag = name();", "tag", "for _ in 0..2 {", "tag = other();", 1),
            // The tag is the same in each turn, or there is no other turn.
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..2 {", "", 0),
            ("let mut tag = name();", "\"a\"", "for _ in 0..2 { tag = \"a\";", "tag = \"b\";", 0),
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..2 {", "{ let mut tag = \"x\"; tag = \"b\"; }", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "tag = \"b\"; break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "if other() {", "tag = \"b\";", 0),
            // All ways after the change leave the loop.
            ("let mut tag = \"a\";", "\"a\"", "loop {", "tag = \"b\"; note(); break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "retag(&mut tag); note(); return;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "return retag(&mut tag);", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "if retag(&mut tag) { note(); } break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "tag = if known { continue; } else { \"b\" }; break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "if known { tag = \"b\"; } break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "if known { tag = \"b\"; note(); break; }", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "if known { tag = \"b\"; } else { continue; } break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "match known { true => tag = \"b\", _ => continue } break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "'set: { tag = \"b\"; if known { break 'set; } note(); } break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "rows.iter().for_each(|_| { tag = \"b\"; return; }); break;", 0),
            ("let mut tag = \"a\";", "\"a\"", "'all: loop {", "for _ in rows { if known { break 'all; } tag = \"b\"; } break;", 0),
            // One of them goes on to the next turn.
            ("let mut tag = \"a\";", "\"a\"", "loop {", "tag = \"b\"; if known { continue; } break;", 1),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "'set: { tag = \"b\"; if known { break 'set; } break; }", 1),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "for _ in rows { tag = \"b\"; break; } note();", 1),
            ("let mut tag = \"a\";", "\"a\"", "loop {", "rows.iter().for_each(|_| { tag = \"b\"; return; }); note();", 1),
            ("let mut tag = \"a\";", "\"a\"", "'all: loop {", "for _ in rows { if known { continue 'all; } tag = \"b\"; } break;", 1),
            ("let mut tag = \"a\";", "\"a\"", "'all: loop {", "for _ in rows { if known { continue 'all; } tag = \"b\"; continue; } break;", 1),
            // A loop that the code limits to one turn.
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..1 {", "tag = \"b\";", 0),
            ("let mut tag = \"a\";", "\"a\"", "for _ in rows.iter().take(1) {", "tag = \"b\";", 0),
            ("let mut tag = \"a\";", "\"a\"", "for _ in 0..=1 {", "tag = \"b\";", 1),
        ] {
            let body = format!(
                "{before}\nlet dir = temp_dir({first});\nstd::fs::create_dir(dir.join(\"doc\")).unwrap();\n{head}\nlet dir = temp_dir(tag);\n\
                 std::fs::write(dir.join(\"doc/a.txt\"), b\"a\").unwrap();\n{after}\n}}"
            );
            assert_eq!(in_test(&body), count, "{body}");
        }
        let one_turn = "let mut tag = \"a\";\nfor _ in 0..2 {\nlet dir = temp_dir(tag);\nstd::fs::create_dir(dir.join(\"doc\")).unwrap();\n\
                        let dir = temp_dir(tag);\nstd::fs::write(dir.join(\"doc/a.txt\"), b\"a\").unwrap();\ntag = \"b\";\n}";
        assert_eq!(in_test(one_turn), 0, "both calls of a turn have one tag");
    }

    #[test]
    fn a_part_that_names_no_folder_is_left_out_of_the_path() {
        for (path, made, count) in [
            ("./art.txt", "", 0),
            (".//art.txt", "", 0),
            ("/doc/art.txt", "", 0),
            ("../doc/art.txt", "", 0),
            ("./doc/art.txt", "", 1),
            ("doc/../art.txt", "", 1),
            ("doc/./art.txt", "std::fs::create_dir(dir.join(\"doc\")).unwrap();\n", 0),
            ("doc/art.txt", "std::fs::create_dir(dir.join(\"./doc\")).unwrap();\n", 0),
        ] {
            let body = format!("let dir = TempDir::new(\"ahead\");\n{made}std::fs::write(dir.join(\"{path}\"), b\"a\").unwrap();");
            assert_eq!(in_test(&body), count, "{body}");
        }
    }

    #[test]
    fn the_hit_names_the_folder_and_takes_a_reason() {
        let found = hits(SRC);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "nothing makes the folder `doc` in the test folder `dir`")]);
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unmade-folder") && failed.contains("create_dir_all"), "{failed}");
        let allowed = SRC.replace("    save(", "    // test-lint: allow unmade-folder the save has to fail\n    save(");
        assert_ne!(SRC, allowed);
        assert_eq!(hits(&allowed), []);
    }
}
