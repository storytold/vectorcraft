//! The tests that a change adds or edits, by name. `cargo xtask ci changed` runs them before all others
//! (xtask/src/changed.rs).
//!
//! A test counts when the change touches code of its function, from the first attribute to the closing
//! brace. Where the change only takes lines out, it touches the line before them and the line after them.
//! A test also counts when the change touches a helper that it uses: a function, a type, a constant, a
//! macro or an `impl` in the test code of the same file that the test names, or that another such helper
//! names. All tests of a module count when the change touches the module's own line, or a `cfg` around the
//! tests other than `cfg(test)`. A new import, a comment and the code under test make no other test count.
//!
//! A test that an `#[ignore]` or a `cfg` in its own file keeps from running on this computer does not
//! count. A test whose name a macro of the file writes is not found. A change of the line `mod name;` and its
//! attributes does not count for the tests in the file of that module.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use super::moved_code::{attribute_end, declared};
use super::{
    File, MAX_FILE, Target, TestFn, cfg_requires_test, cfg_value, cfgs_at, changed_in, git, in_regions, is_ident, is_scanned, line_diff,
    lines_in_literals, mask_parts, name_at, read_git_blob_verbatim, read_small, skip_ws, words,
};

/// The system that the tests run on.
const HERE: Target = Target { os: std::env::consts::OS, family: std::env::consts::FAMILY, arch: std::env::consts::ARCH };

/// The tests of one file that a change adds or edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedTests {
    /// The path of the file in the repository.
    pub file: String,
    /// The names of the functions, without their modules.
    pub names: Vec<String>,
}

/// The tests that differ between the working tree of the repository `root` and the commit that it left
/// `base` at, in the files that Git tracks.
pub fn since(root: &Path, base: &str) -> Result<Vec<ChangedTests>, String> {
    let base = git(root, &["merge-base", "HEAD", base])?;
    let read_base = |path: &str| read_git_blob_verbatim(root, &base, path, MAX_FILE);
    let changed = changed_in(root, &line_diff(root, &base)?, &read_base, &|_, _| false);
    let found = changed.into_iter().filter(|(path, _)| is_scanned(path)).filter_map(|(file, lines)| {
        // A file that is gone has no text and no tests.
        let names = in_file(&file, &read_small(root, &file)?, lines.as_ref());
        (!names.is_empty()).then_some(ChangedTests { file, names })
    });
    Ok(found.collect())
}

/// The tests in the file `path` with the text `src` that a change of `lines` adds or edits. Without
/// `lines` the file is new.
fn in_file(path: &str, src: &str, lines: Option<&BTreeSet<usize>>) -> Vec<String> {
    let file = File::new(path, src);
    let code = mask_parts(src, true, false);
    let code: Vec<&[u8]> = code.split(|&c| c == b'\n').collect();
    // A blank line in a literal is part of its value.
    let literals = lines_in_literals(src);
    let has_code = |line: usize| literals.contains(&line) || code.get(line - 1).is_some_and(|text| !text.trim_ascii().is_empty());
    let is_changed = |from: usize, to: usize| {
        let range = file.lines.of(from)..=file.lines.of(to);
        lines.is_none_or(|lines| lines.range(range).any(|&line| has_code(line)))
    };
    let mut found = vec![];
    declarations(&file.m, 0, file.m.len(), &mut found);
    let (modules, others): (Vec<Helper>, Vec<Helper>) = found.into_iter().partition(|d| d.kind == "mod");
    let helpers = helpers(&file, others);
    let mut names: HashSet<&[u8]> = helpers.iter().filter(|h| is_changed(h.from, h.to)).flat_map(Helper::names).collect();
    let uses = |names: &HashSet<&[u8]>, from: usize, to: usize| identifiers(&file.m[from..=to]).any(|word| names.contains(word));
    loop {
        let users = helpers.iter().filter(|h| uses(&names, h.from, h.to));
        let more: Vec<&[u8]> = users.flat_map(Helper::names).filter(|name| !names.contains(name)).collect();
        if more.is_empty() {
            break;
        }
        names.extend(more);
    }
    // What decides whether the test is built, outside its function.
    let around = |t: &TestFn| {
        let modules = modules.iter().filter(|d| d.from <= t.fn_at && t.fn_at <= d.to).map(|d| d.header);
        let cfgs = cfgs_at(&file.cfgs, t.fn_at).into_iter().filter(|(pred, ..)| pred.trim() != "test").map(|(_, from, to)| (from, to));
        modules.chain(cfgs).any(|(from, to)| is_changed(from, to))
    };
    let counts = |t: &&TestFn| runs_here(&file, t) && (is_changed(t.attr, t.close) || uses(&names, t.attr, t.close) || around(t));
    file.tests.iter().filter(counts).map(|t| t.name.clone()).collect()
}

/// Whether nothing in `file` keeps the test `t` from running on this computer.
fn runs_here(file: &File, t: &TestFn) -> bool {
    // In a `cfg_attr`, a comma is before the word. nextest leaves such a test out where its condition holds.
    let ignored = words(&file.m, b"ignore", t.attr, t.fn_at).into_iter().any(|at| file.m[..at].trim_ascii_end().ends_with(b"["));
    !ignored && cfgs_at(&file.cfgs, t.fn_at).iter().all(|(pred, ..)| cfg_value(pred, &HERE) != Some(false))
}

/// A declaration that tests can use, or a module.
struct Helper<'a> {
    kind: &'static str,
    /// Its name, or the names in the header of an `impl`.
    names: Vec<&'a [u8]>,
    /// The offsets of its first and its last byte.
    from: usize,
    to: usize,
    /// The offsets where its part between the attributes and the body starts and ends.
    header: (usize, usize),
}

impl<'a> Helper<'a> {
    fn names(&self) -> impl Iterator<Item = &'a [u8]> {
        self.names.iter().copied()
    }
}

/// Those of the declarations `found` in `file` that are in its test code, without the tests. An `impl` has
/// the names of the types and the traits in its header that this code declares.
fn helpers<'a>(file: &File, mut found: Vec<Helper<'a>>) -> Vec<Helper<'a>> {
    // The region of an item with its own `cfg(test)` starts inside that attribute. An item without a body, such as
    // a constant, has no region of its own.
    let only_in_tests = |at| in_regions(&file.regions, at) || cfgs_at(&file.cfgs, at).iter().any(|(pred, ..)| cfg_requires_test(pred.as_bytes()));
    found.retain(|h| only_in_tests(h.header.0) && !file.tests.iter().any(|t| h.from <= t.fn_at && t.fn_at <= h.to));
    let declared: HashSet<&[u8]> = found.iter().filter(|h| h.kind != "impl").flat_map(Helper::names).collect();
    for helper in &mut found {
        helper.names.retain(|name| declared.contains(name));
    }
    found
}

/// Adds the declarations between `from` and `to` of the masked code `m` to `out`, also those in a module,
/// an `impl`, a `trait` or a macro call.
fn declarations<'a>(m: &'a [u8], from: usize, to: usize, out: &mut Vec<Helper<'a>>) {
    let mut at = skip_ws(m, from);
    while at < to {
        let mut head = at;
        while let Some(end) = attribute_end(m, head) {
            // `#![…]` belongs to the file or the module around it.
            let inner = m[head..].starts_with(b"#!");
            head = skip_ws(m, end + 1);
            if inner {
                at = head;
            }
        }
        let Some(found) = declared(m, head).filter(|d| d.end < to) else {
            at = skip_ws(m, name_at(m, head).1.max(head + 1));
            continue;
        };
        let body = found.body.filter(|_| matches!(found.kind, "mod" | "impl" | "trait" | "macro"));
        if let Some((open, close)) = body {
            declarations(m, open + 1, close, out);
        }
        let header_end = body.map_or(found.end, |(open, _)| open);
        let header = &m[head..header_end];
        let names = match found.kind {
            "use" | "mod" | "macro" => vec![],
            "impl" => identifiers(header).collect(),
            _ => identifiers(header).find(|word| *word == found.name.as_bytes()).into_iter().collect(),
        };
        out.push(Helper { kind: found.kind, names, from: at, to: found.end, header: (head, header_end) });
        at = skip_ws(m, found.end + 1);
    }
}

/// The names and keywords in the masked code `m`.
fn identifiers(m: &[u8]) -> impl Iterator<Item = &[u8]> {
    m.split(|&c| !is_ident(c) && c < 0x80).filter(|word| !word.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "\
pub fn code() -> usize {
    1
}

#[cfg(test)]
mod tests {
    use super::code;

    const LIMIT: usize = 3;

    struct Shape(usize);

    impl Shape {
        fn sides(&self) -> usize {
            self.0
        }
    }

    fn triangle() -> Shape {
        Shape(LIMIT)
    }

    /// Adds one.
    fn more(n: usize) -> usize {
        n + 1
    }

    macro_rules! same {
        ($a:expr) => {
            assert_eq!($a, $a)
        };
    }

    #[test]
    fn has_sides() {
        assert_eq!(triangle().sides(), 3);
    }

    #[test]
    fn adds() {
        // One more than one.
        assert_eq!(more(1), 2);
    }

    #[test]
    fn stays() {
        same!(code());
    }

    #[test]
    #[ignore = \"takes an hour\"]
    fn waits() {
        assert_eq!(more(2), 3);
    }

    #[test]
    #[cfg(any())]
    fn is_for_another_system() {
        assert_eq!(more(3), 4);
    }
}
";

    /// The tests that a change of the line with `text` in [`SOURCE`] adds or edits.
    fn for_line(text: &str) -> Vec<String> {
        let line = SOURCE.lines().position(|line| line.contains(text)).unwrap() + 1;
        in_file("crates/a/src/lib.rs", SOURCE, Some(&BTreeSet::from([line])))
    }

    #[test]
    fn a_change_counts_for_the_test_around_it_and_for_the_users_of_a_helper() {
        for (line, tests) in [
            ("triangle().sides(), 3", vec!["has_sides"]),
            ("fn adds()", vec!["adds"]),
            // A helper, one that another helper uses, a method and a macro.
            ("fn more(n", vec!["adds"]),
            ("const LIMIT", vec!["has_sides"]),
            ("self.0", vec!["has_sides"]),
            ("assert_eq!($a, $a)", vec!["stays"]),
            // A comment, an import and the code under test.
            ("// One more", vec![]),
            ("/// Adds one", vec![]),
            ("use super::code", vec![]),
            ("    1", vec![]),
        ] {
            assert_eq!(for_line(line), tests, "{line}");
        }
    }

    #[test]
    fn a_blank_line_counts_in_a_literal_and_not_between_statements() {
        let src = "\
#[cfg(test)]
mod tests {
    #[test]
    fn has_three_lines() {
        let text = \"one

three\";

        assert_eq!(text.lines().count(), 3);
    }
}
";
        let of = |line: usize| in_file("crates/a/src/lib.rs", src, Some(&BTreeSet::from([line])));
        assert_eq!([6, 8].map(of), [vec!["has_three_lines"], vec![]]);
    }

    #[test]
    fn a_test_that_does_not_run_here_does_not_count() {
        assert_eq!(["more(2), 3", "more(3), 4"].map(for_line), [[""; 0]; 2]);
        let all = |cfg: &str| in_file("crates/a/src/lib.rs", &SOURCE.replace("any()", cfg), None);
        let other = if cfg!(windows) { "unix" } else { "windows" };
        for never in ["any()", other] {
            assert_eq!(all(never), ["has_sides", "adds", "stays"], "{never}");
        }
        assert_eq!(all("all()"), ["has_sides", "adds", "stays", "is_for_another_system"]);
    }

    #[test]
    fn a_helper_with_its_own_cfg_and_a_test_ignored_elsewhere_count() {
        let src = "\
#[cfg(test)]
fn three() -> usize {
    3
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg_attr(any(), ignore)]
    fn uses_three() {
        assert_eq!(super::three(), 3);
    }

    #[test]
    fn is_apart() {}
}
";
        for line in [1, 3, 11] {
            assert_eq!(in_file("crates/a/src/lib.rs", src, Some(&BTreeSet::from([line]))), ["uses_three"], "{line}");
        }
    }

    /// A constant has no body, and its type and its value can hold a `;`.
    #[test]
    fn a_constant_with_its_own_cfg_counts_for_its_users_and_one_of_the_code_under_test_does_not() {
        let src = "\
#[cfg(test)]
const SIDES: [usize; 1] = [3];

const LIMIT: usize = 3;

#[cfg(test)]
mod tests {
    #[test]
    fn uses_both() {
        assert_eq!(super::SIDES[0], super::LIMIT);
    }

    #[test]
    fn is_apart() {}
}
";
        let of = |line: usize| in_file("crates/a/src/lib.rs", src, Some(&BTreeSet::from([line])));
        assert_eq!([1, 2].map(of), [["uses_both"]; 2]);
        assert_eq!(of(4), [""; 0]);
    }

    /// A change that takes out the code before a module touches the line of its `cfg(test)`, and that counts
    /// for no test.
    #[test]
    fn a_change_of_a_module_or_its_cfg_counts_for_the_tests_in_it() {
        let src = "\
#[cfg(test)]
mod tests {
    #[test]
    fn outside() {}

    #[cfg(all())]
    mod inner {
        #[test]
        fn inside() {}
    }
}
";
        let of = |line: usize| in_file("crates/a/src/lib.rs", src, Some(&BTreeSet::from([line])));
        assert_eq!([1, 2].map(of), [vec![], vec!["outside", "inside"]]);
        assert_eq!([6, 7, 9].map(of), [["inside"]; 3]);
        assert_eq!(of(4), ["outside"]);
    }

    /// The base changes a test after the branch left it, which is not the branch's change.
    #[test]
    fn the_tests_of_a_branch_are_those_that_it_changed_since_it_left_the_base() {
        let repo = tempfile::Builder::new().prefix("test-lint-changed-tests-").tempdir().unwrap();
        let root = repo.path();
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let git = |args: &[&str]| git(root, &[&identity, args].concat()).unwrap();
        let commit = |files: &[(&str, String)]| {
            for (path, src) in files {
                std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                std::fs::write(root.join(path), src).unwrap();
            }
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", "files"]);
        };
        let test = |name: &str, n: usize| format!("#[test]\nfn {name}() {{\n    assert_eq!(two(), {n});\n}}\n");
        let [edited, theirs] = ["crates/a/src/tests.rs", "crates/b/src/tests.rs"];
        let [new, gone, outside] = ["crates/b/tests/new.rs", "crates/b/tests/gone.rs", "tools/src/tests.rs"];
        git(&["init", "--quiet", "--initial-branch=base"]);
        commit(&[(edited, test("stays", 2) + &test("changes", 1)), (theirs, test("is_theirs", 1)), (gone, test("goes", 2))]);
        git(&["checkout", "--quiet", "-b", "branch"]);
        std::fs::remove_file(root.join(gone)).unwrap();
        commit(&[(edited, test("stays", 2) + &test("changes", 2)), (new, test("is_new", 2)), (outside, test("is_outside", 2))]);
        git(&["checkout", "--quiet", "base"]);
        commit(&[(theirs, test("is_theirs", 2))]);
        git(&["checkout", "--quiet", "branch"]);
        let found = |file: &str, name: &str| ChangedTests { file: file.to_owned(), names: vec![name.to_owned()] };
        let expected = [found(edited, "changes"), found(new, "is_new")];
        assert_eq!(since(root, "base").unwrap(), expected);
        git(&["merge", "--quiet", "--no-edit", "base"]);
        assert_eq!(since(root, "base").unwrap(), expected);
        assert!(since(root, "no-such-branch").is_err());
    }
}
