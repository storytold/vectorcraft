//! The `stale-path` rule: a page of the documentation that names a file the repository does not have.
//!
//! A change that moves `crates/eps/src/import/ate.rs` to another crate leaves each page that names it with a
//! path that leads nowhere. Nothing else reads these paths, so the page stays wrong.
//!
//! The rule reads the Markdown files of the repository. It takes a text between backticks as a path when it is
//! one of a file with an extension, as `crates/eps/src/lib.rs`, also with the lines after a `:`, or of a crate,
//! as `crates/eps`. The path has to start at the root of the repository, with a folder that is there. It
//! reports a path that the work tree does not have when
//!
//! - the base has it, so the change moved or deleted it, on whichever line of whichever page it stands;
//! - or the change adds the path to the page or edits its line.
//!
//! It does not report a path of a crate that the repository never had, such as one of craft-libs, or one with
//! the name of a `craft-` repository or crate just before or after it. It leaves out code blocks, paths
//! that Git ignores, paths with a `*` or a `{…}`, and folders inside a crate. It does not read the comments of
//! the source files, or check that a test which the page names is in the file.
//!
//! `cargo xtask test-lint --all` lists every such path. To keep one, as in a page about the past, write
//! `<!-- test-lint: allow stale-path <reason> -->` on its line or on the line above.

use std::collections::BTreeSet;
use std::path::Path;

use super::{ALLOW, Hit, MAX_FILE, Rule, git, parallel, read_git_blob_verbatim, read_small};

/// The folders whose folders are the crates of the workspace.
const CRATES: [&str; 2] = ["crates", "apps"];

/// How many bytes before and after a path can name the repository that it belongs to.
const BEFORE: usize = 80;
const AFTER: usize = 20;

/// The files of a tree.
struct Tree(BTreeSet<String>);

impl Tree {
    /// Whether the tree has the file or the folder `path`.
    fn has(&self, path: &str) -> bool {
        self.0.contains(path) || self.has_folder(path)
    }

    fn has_folder(&self, path: &str) -> bool {
        let inside = format!("{path}/");
        self.0.range(inside.clone()..).next().is_some_and(|first| first.starts_with(&inside))
    }

    /// Whether the tree has the crate of `path`, or for a path outside the crates its first folder.
    fn has_home(&self, path: &str) -> bool {
        let mut names = path.split('/');
        let (first, second) = (names.next().unwrap_or_default(), names.next().unwrap_or_default());
        if CRATES.contains(&first) { self.has_folder(&format!("{first}/{second}")) } else { self.has_folder(first) }
    }
}

/// The paths that the change since `base` leaves without a file. `files` are the files of the work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let list = git(root, &["ls-tree", "-r", "-z", "--name-only", base])?;
    let before = Tree(list.split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect());
    let counts = |line: &str, path: &str, old: Option<&str>| before.has(path) || !old.is_some_and(|old| old.lines().any(|before| before == line));
    hits(root, files, &before, &|page| read_git_blob_verbatim(root, base, page, MAX_FILE), &counts)
}

/// Every path of the pages that has no file.
pub(super) fn all(root: &Path, files: &[String]) -> Result<Vec<Hit>, String> {
    hits(root, files, &Tree(BTreeSet::new()), &|_| None, &|_, _, _| true)
}

/// The paths without a file in the pages among `files`, when `before` or the work tree has their crate and
/// `counts` accepts them by the line, the path and the text that `read_old` gives for the page.
fn hits(
    root: &Path,
    files: &[String],
    before: &Tree,
    read_old: &(dyn Fn(&str) -> Option<String> + Sync),
    counts: &(dyn Fn(&str, &str, Option<&str>) -> bool + Sync),
) -> Result<Vec<Hit>, String> {
    let now = Tree(files.iter().cloned().collect());
    let pages: Vec<&String> = files.iter().filter(|path| path.ends_with(".md")).collect();
    let found = parallel::map(&pages, |page| {
        let Some(text) = read_small(root, page) else { return vec![] };
        let mut gone = named(&text);
        gone.retain(|(_, _, path)| !now.has(path) && (now.has_home(path) || before.has(path)));
        if gone.is_empty() {
            return vec![];
        }
        let old = read_old(page);
        gone.retain(|(_, line, path)| counts(line, path, old.as_deref()));
        gone.into_iter().map(|(at, _, path)| hit(page, at, path)).collect::<Vec<Hit>>()
    });
    let mut found: Vec<Hit> = found.into_iter().flatten().collect();
    if !found.is_empty() {
        let paths: Vec<&str> = found.iter().map(|hit| hit.note.split('`').nth(1).unwrap_or_default()).collect();
        // Git fails when it ignores none of them.
        let ignored = git(root, &[&["check-ignore", "--"][..], &paths[..]].concat()).unwrap_or_default();
        let ignored: BTreeSet<&str> = ignored.lines().collect();
        found.retain(|hit| !hit.note.split('`').nth(1).is_some_and(|path| ignored.contains(path)));
    }
    found.sort();
    Ok(found)
}

fn hit(page: &str, line: usize, path: &str) -> Hit {
    let note = format!("`{path}` is not in the repository");
    let (rule, test) = (Rule::StalePath, String::new());
    Hit { path: page.to_owned(), line, rule, test, note, first: line, last: line, gates: vec![], report_only: false, column: 0 }
}

/// The paths that a page names, each with the number and the text of its line.
fn named(text: &str) -> Vec<(usize, &str, &str)> {
    let allow = format!("{ALLOW}{} ", Rule::StalePath.id());
    let mut found = vec![];
    // The fence of the code block that the line is in.
    let mut code: Option<&str> = None;
    let mut allowed = false;
    for (n, line) in text.lines().enumerate() {
        let above = std::mem::replace(&mut allowed, line.contains(&allow));
        let fence = fence(line);
        if let Some(open) = code {
            // The end of the block has a fence as long as the start, and nothing after it.
            if fence.starts_with(open) && line.trim() == fence {
                code = None;
            }
            continue;
        }
        if !fence.is_empty() {
            code = Some(fence);
            continue;
        }
        if above || allowed {
            continue;
        }
        let mut at = 0;
        for (part, span) in line.split('`').enumerate() {
            let (from, to) = (at, at + span.len());
            at = to + 1;
            if part % 2 == 1
                && let Some(path) = path_of(span)
                && !is_elsewhere(line, from, to)
            {
                found.push((n + 1, line, path));
            }
        }
    }
    found
}

/// The three or more `` ` `` or `~` that `line` starts with, or an empty text.
fn fence(line: &str) -> &str {
    let line = line.trim_start();
    let length = |mark: char| line.len() - line.trim_start_matches(mark).len();
    let length = length('`').max(length('~'));
    // A `` ``` `` with a `` ` `` after it is code in a line.
    if length < 3 || (line.starts_with('`') && line[length..].contains('`')) { "" } else { &line[..length] }
}

/// The path of a file or a crate that `span` is, without the lines after its `:`.
fn path_of(span: &str) -> Option<&str> {
    let (path, lines) = span.split_once(':').unwrap_or((span, ""));
    let is_lines = lines.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '-' | ':'));
    let is_name = |name: &str| !name.is_empty() && !name.starts_with("..") && name != ".";
    let is_plain = path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'));
    if !is_lines || !is_plain || !path.split('/').all(is_name) {
        return None;
    }
    let (folder, file) = path.rsplit_once('/')?;
    let has_extension = file.rsplit_once('.').is_some_and(|(name, extension)| !name.is_empty() && !extension.is_empty());
    (has_extension || CRATES.contains(&folder)).then_some(path)
}

/// Whether the text around `from..to` in `line` names another repository or crate that the path is in, as
/// "`crates/geom/src/arc.rs` in craft-libs" does.
fn is_elsewhere(line: &str, from: usize, to: usize) -> bool {
    let start = (from.saturating_sub(BEFORE)..=from).find(|&at| line.is_char_boundary(at)).unwrap_or(from);
    let end = (to..=line.len()).take_while(|&at| at <= to + AFTER).filter(|&at| line.is_char_boundary(at)).last().unwrap_or(to);
    // `vectorcraft-cli` is a crate of this repository.
    let names_one = |text: &str| text.match_indices("craft-").any(|(at, _)| !text[..at].ends_with(|c: char| c.is_alphanumeric()));
    names_one(&line[start..from]) || names_one(&line[to..end])
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git};
    use super::{all, named, since};

    /// A repository with the files `base`, and then with the files `work` alone.
    fn repo(base: &[(&str, &str)], work: &[(&str, &str)]) -> (tempfile::TempDir, String, Vec<String>) {
        let repo = tempfile::Builder::new().prefix("test-lint-stale-path-").tempdir().unwrap();
        let root = repo.path();
        let write = |files: &[(&str, &str)]| {
            for (path, text) in files {
                std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                std::fs::write(root.join(path), text).unwrap();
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
        let files = crate::repo_files(root).unwrap();
        (repo, tree, files)
    }

    /// The pages and lines of the hits when the files of `base` change to those of `work`.
    fn hits(base: &[(&str, &str)], work: &[(&str, &str)]) -> Vec<(String, usize)> {
        let (repo, tree, files) = repo(base, work);
        since(repo.path(), &tree, &files).unwrap().into_iter().map(|hit| (hit.path, hit.line)).collect()
    }

    const CODE: (&str, &str) = ("crates/eps/src/lib.rs", "");
    const PAGE: &str = "docs/page.md";

    fn on(line: usize) -> Vec<(String, usize)> {
        vec![(PAGE.to_owned(), line)]
    }

    #[test]
    fn a_file_that_moves_leaves_a_hit_on_each_page_that_names_it() {
        let page = "# Page\n\nThe reader is `crates/eps/src/ate.rs`.\n";
        let (old, new) = (("crates/eps/src/ate.rs", ""), ("crates/eps-read/src/ate.rs", ""));
        assert_eq!(hits(&[CODE, old, (PAGE, page)], &[CODE, new, (PAGE, page)]), on(3));
        let fixed = page.replace("eps/", "eps-read/");
        assert_eq!(hits(&[CODE, old, (PAGE, page)], &[CODE, new, (PAGE, &fixed)]), []);
        let lines = page.replace("ate.rs", "ate.rs:12-20");
        assert_eq!(hits(&[CODE, old, (PAGE, &lines)], &[CODE, new, (PAGE, &lines)]), on(3), "with lines");
        let after = page.replace("The reader", "`apps/vectorcraft-cli` runs it. The reader");
        assert_eq!(hits(&[CODE, old, (PAGE, &after)], &[CODE, new, (PAGE, &after)]), on(3), "after another crate");
        let krate = page.replace("crates/eps/src/ate.rs", "crates/eps");
        assert_eq!(hits(&[CODE, (PAGE, &krate)], &[new, (PAGE, &krate)]), on(3), "a crate that is gone");
    }

    #[test]
    fn a_path_that_was_wrong_before_counts_when_its_line_changes() {
        let page = "The reader is `crates/eps/src/gone.rs`.\n";
        assert_eq!(hits(&[CODE, (PAGE, "# Page\n")], &[CODE, (PAGE, page)]), on(1), "a new line");
        assert_eq!(hits(&[CODE], &[CODE, (PAGE, page)]), on(1), "a new page");
        assert_eq!(hits(&[CODE, (PAGE, page)], &[CODE, (PAGE, &page.replace("reader", "writer"))]), on(1), "an edited line");
        assert_eq!(hits(&[CODE], &[CODE, (PAGE, &format!("```\nls\n```\n{page}"))]), on(4), "after a code block");
        let below = format!("# Page\n\n{page}");
        assert_eq!(hits(&[CODE, (PAGE, page)], &[CODE, (PAGE, &below)]), [], "a line that moves");
        let (repo, _, files) = repo(&[CODE], &[CODE, (PAGE, page)]);
        assert_eq!(all(repo.path(), &files).unwrap().len(), 1);
    }

    #[test]
    fn a_path_that_is_no_file_of_the_repository_is_not_reported() {
        let ignore = (".gitignore", "/crates/eps/fuzz/made.txt\n");
        for text in [
            "`crates/eps/src/lib.rs` and `crates/eps`",
            "`crates/geom/src/arc.rs`",
            "craft-libs' `crates/eps/src/arc.rs`",
            "`crates/eps/src/arc.rs` in craft-libs",
            "`crates/eps/src/*.rs` and `crates/eps/src/{a,b}.rs` and `crates/eps/src/….rs`",
            "`crates/eps/src/made`",
            "`crates/eps/fuzz/made.txt`",
            "`src/arc.rs` and `other/arc.rs` and `../crates/eps/src/arc.rs`",
            "crates/eps/src/arc.rs",
            "```\n`crates/eps/src/arc.rs`\n```",
            "~~~text\n`crates/eps/src/arc.rs`\n```\n`crates/eps/src/arc.rs`\n~~~",
            "````\n```\n`crates/eps/src/arc.rs`\n```\n`crates/eps/src/arc.rs`\n````",
        ] {
            assert_eq!(hits(&[CODE, ignore], &[CODE, ignore, (PAGE, text)]), [], "{text}");
        }
    }

    #[test]
    fn an_allow_comment_keeps_a_path() {
        let page = "<!-- test-lint: allow stale-path the page is about the old reader -->\nThe reader was `crates/eps/src/ate.rs`.\n";
        assert_eq!(hits(&[CODE], &[CODE, (PAGE, page)]), []);
        let below = format!("{page}Its tests were in `crates/eps/src/ate/tests.rs`.\n");
        assert_eq!(hits(&[CODE], &[CODE, (PAGE, &below)]), on(3), "only the next line");
    }

    #[test]
    fn the_report_names_the_path_and_what_to_do() {
        let text = "`crates/eps/src/ate.rs`";
        assert_eq!(named(text), [(1, text, "crates/eps/src/ate.rs")]);
        let (repo, tree, files) = repo(&[CODE], &[CODE, (PAGE, text)]);
        let failed = finish(&since(repo.path(), &tree, &files).unwrap(), 0, 1, "main").unwrap_err();
        assert!(failed.contains("docs/page.md:1: [stale-path]: `crates/eps/src/ate.rs`") && failed.contains("where the file is now"), "{failed}");
    }
}
