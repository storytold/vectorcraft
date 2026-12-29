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

use super::flow::{arguments, callables, path_start, plain_let, receiver, unborrowed};
use super::{File, Hit, Rule, TestFn, calls_at, contains, literals_in, norm, unescape, words};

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
    file.tests.iter().flat_map(|t| test_hits(file, t, own_save_makes)).collect()
}

fn test_hits(file: &File, t: &TestFn, own_save_makes: bool) -> Vec<Hit> {
    let m = &file.exec;
    // A `Folder` that the file defines, or takes from an `include!`, can make folders in itself.
    let own_folder = contains(m, b"struct Folder") || contains(m, b"include!");
    let mut fresh = fresh_folders(m, t);
    fresh.retain(|(_, made, _)| !(own_folder && made.ends_with("Folder::new")));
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
            // The last one of the name that is bound before the save.
            let Some((_, _, bound)) = fresh.iter().rfind(|(name, _, bound)| *name == base && bound < at) else { continue };
            let [(text, text_end)] = arguments(m, part)[..] else { continue };
            let Some(path) = literal(file, text, text_end) else { continue };
            let Some((folder, _)) = path.rsplit_once('/') else { continue };
            if !can_be_made(file, &calls, &fresh, (*bound, *at), base, folder) {
                hits.push(file.hit(part, Rule::UnmadeFolder, &t.name, format!("nothing makes the folder `{folder}` in the test folder `{base}`")));
            }
        }
    }
    hits
}

/// The locals of the test that hold a folder made by one of [`FRESH`], each with the path of the call that
/// made it and where its `let` ends.
fn fresh_folders(m: &[u8], t: &TestFn) -> Vec<(String, String, usize)> {
    let mut found = vec![];
    for (name, (from, to)) in words(m, b"let", t.open, t.close).into_iter().filter_map(|at| plain_let(m, at)) {
        let calls = calls_at(m, from, to);
        // The folder itself, and not a part of it: `Folder::new("x").file("doc")`.
        if calls.iter().any(|(_, name, _)| matches!(name.as_str(), "file" | "join")) {
            continue;
        }
        // The system's temporary folder is shared. The testkit's `temp_dir` takes a name.
        let paths = calls
            .iter()
            .filter(|(at, name, method)| !method && (name != "temp_dir" || !arguments(m, *at).is_empty()))
            .map(|(at, name, _)| norm(&m[path_start(m, *at)..*at]) + name);
        if let Some(made) = paths.into_iter().find(|path| FRESH.iter().any(|fresh| path.ends_with(fresh))) {
            found.push((name, made, to));
        }
    }
    found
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

/// Whether the code in `from..to` can have made `folder` in the test folder `base`: it names the folder or a
/// path in it, it gives `base` to a function, or it makes a folder whose path could be in `base`.
fn can_be_made(
    file: &File,
    calls: &[(usize, String, bool)],
    fresh: &[(String, String, usize)],
    (from, to): (usize, usize),
    base: &str,
    folder: &str,
) -> bool {
    let m = &file.exec;
    let named = |from, to| {
        literals_in(file.src, m, from, to).iter().any(|text| {
            let text = String::from_utf8_lossy(text);
            text.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    let is_base = |arg: &str| {
        let arg = arg.trim_start_matches('&');
        arg == base || arg.strip_prefix(base).is_some_and(|rest| matches!(rest, ".path()" | ".clone()" | ".to_path_buf()" | ".as_path()"))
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
            let path = norm(&m[start..end]);
            let root = path.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default();
            if root != base && fresh.iter().any(|(name, _, bound)| name == root && bound < at) {
                // Even a matching folder name inside this path belongs to the other test folder.
                if named(text_from, start) {
                    return true;
                }
                text_from = end;
                continue;
            }
            let part = path.strip_prefix(base).map(|part| part.strip_prefix(".path()").unwrap_or(part));
            if !matches!(part, Some(".file(\"\")" | ".join(\"\")")) {
                return true;
            }
        } else if args.iter().any(|&(from, to)| is_base(&norm(&m[from..to]))) {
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
