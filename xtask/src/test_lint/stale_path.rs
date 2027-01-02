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
//! - or the change adds the path to the page or edits its line. A line that comes from a page which the change
//!   deletes or renames is not a new one. Each line of the base accounts for one such line, so a copy of a line
//!   counts.
//!
//! It does not report a path of a crate that the repository never had, such as one of craft-libs, or one with
//! the name of a `craft-` repository or crate just before or after it. It leaves out code blocks, with a fence
//! or with four spaces, also those in a block quote or a list item ([`blocks`]). It leaves out paths that Git
//! ignores, paths with a `*` or a `{…}`, and folders inside a crate. It does not read the comments of
//! the source files, or check that a test which the page names is in the file.
//!
//! It reads each line by itself. When code between backticks goes over the end of a line, it can miss a path in
//! that code or after it on the next line.
//!
//! `cargo xtask test-lint --all` lists every such path in the crates and folders that the repository has. To
//! keep one, as in a page about the past, write `<!-- test-lint: allow stale-path <reason> -->` before it on its
//! line, or at the end of the line above. A line of a paragraph that starts with a comment ends the paragraph,
//! and Markdown shows the rest of that line without its formatting.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::{ALLOW, Hit, Rule, git, git_search, parallel, read_small, texts_at};
use blocks::Blocks;

mod blocks;

/// The folders whose folders are the crates of the workspace.
const CRATES: [&str; 2] = ["crates", "apps"];

/// How many bytes before and after a path can name the repository that it belongs to.
const BEFORE: usize = 80;
const AFTER: usize = 20;
/// How many paths one `git check-ignore` reads.
const CHECKED: usize = 100;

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
    let now: HashSet<&String> = files.iter().collect();
    let gone: Vec<String> = before.0.iter().filter(|path| path.ends_with(".md") && !now.contains(path)).cloned().collect();
    let gone = texts_at(root, base, &gone)?;
    let mut moved = Places::default();
    gone.values().for_each(|text| moved.add(text));

    let mut hits = vec![];
    let found = without_file(root, files, &before);
    let pages: Vec<String> = found.iter().map(|(page, _)| page.clone()).collect();
    let old = texts_at(root, base, &pages)?;
    for (page, places) in &found {
        let mut stayed = Places::default();
        old.get(page).into_iter().for_each(|text| stayed.add(text));
        for (at, line, path) in places {
            if before.has(path) || !(stayed.take(line, path) || moved.take(line, path)) {
                hits.push(hit(page, *at, path));
            }
        }
    }
    not_ignored(root, hits)
}

/// Every path of the pages that has no file, in the crates and folders that the work tree has.
pub(super) fn all(root: &Path, files: &[String]) -> Result<Vec<Hit>, String> {
    let found = without_file(root, files, &Tree(BTreeSet::new()));
    not_ignored(root, found.iter().flat_map(|(page, places)| places.iter().map(move |(at, _, path)| hit(page, *at, path))).collect())
}

/// How often each path stands on a line with a certain text. A line in a code block or under an allow comment
/// does not count.
#[derive(Default)]
struct Places(HashMap<(String, String), usize>);

impl Places {
    /// Adds the lines of the page `text`.
    fn add(&mut self, text: &str) {
        for (_, line, path) in named(text) {
            *self.0.entry((line.to_owned(), path.to_owned())).or_default() += 1;
        }
    }

    /// Whether `path` still stands on such a line, of which this takes one out.
    fn take(&mut self, line: &str, path: &str) -> bool {
        let left = self.0.get_mut(&(line.to_owned(), path.to_owned())).filter(|left| **left > 0);
        left.map(|left| *left -= 1).is_some()
    }
}

/// The paths of a page, each with the number and the text of its line.
type OnPage = Vec<(usize, String, String)>;

/// The pages among `files` that name a path without a file, when `before` or the work tree has its crate.
fn without_file(root: &Path, files: &[String], before: &Tree) -> Vec<(String, OnPage)> {
    let now = Tree(files.iter().cloned().collect());
    let pages: Vec<&String> = files.iter().filter(|path| path.ends_with(".md")).collect();
    let found = parallel::map(&pages, |page| {
        let text = read_small(root, page).unwrap_or_default();
        let is_gone = |path: &str| !now.has(path) && (now.has_home(path) || before.has(path));
        let gone = named(&text).into_iter().filter(|(_, _, path)| is_gone(path));
        ((*page).clone(), gone.map(|(at, line, path)| (at, line.to_owned(), path.to_owned())).collect::<OnPage>())
    });
    found.into_iter().filter(|(_, places)| !places.is_empty()).collect()
}

/// The hits of `found` without the paths that Git ignores, in the order of their pages and lines.
fn not_ignored(root: &Path, mut found: Vec<Hit>) -> Result<Vec<Hit>, String> {
    let paths: BTreeSet<&str> = found.iter().map(path_in).collect();
    let ignored = ignored(root, &paths.into_iter().collect::<Vec<&str>>())?;
    found.retain(|hit| !ignored.contains(path_in(hit)));
    found.sort();
    Ok(found)
}

/// The path that `hit` reports.
fn path_in(hit: &Hit) -> &str {
    hit.note.split('`').nth(1).unwrap_or_default()
}

/// Those of `paths` that Git ignores.
fn ignored(root: &Path, paths: &[&str]) -> Result<HashSet<String>, String> {
    let mut ignored = HashSet::new();
    for paths in paths.chunks(CHECKED) {
        let list = git_search(root, &[&["check-ignore", "--"][..], paths].concat())?;
        ignored.extend(list.lines().map(str::to_owned));
    }
    Ok(ignored)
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
    let (mut blocks, mut allowed) = (Blocks::default(), false);
    for (n, line) in text.lines().enumerate() {
        let above = std::mem::replace(&mut allowed, line.contains(&allow));
        if blocks.is_code(line) || above || allowed {
            continue;
        }
        for (from, to) in code_spans(line) {
            if let Some(path) = path_of(line[from..to].trim())
                && !is_elsewhere(line, from, to)
            {
                found.push((n + 1, line, path));
            }
        }
    }
    found
}

/// The places of the code in `line`, each between two runs of backticks of the same length.
fn code_spans(line: &str) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = vec![];
    for (at, _) in line.match_indices('`') {
        match runs.last_mut() {
            Some((_, end)) if *end == at => *end += 1,
            _ => runs.push((at, at + 1)),
        }
    }
    let (mut spans, mut first) = (vec![], 0);
    while let Some(&(open, from)) = runs.get(first) {
        let escaped = line.as_bytes()[..open].iter().rev().take_while(|&&c| c == b'\\').count() % 2;
        let width = from - open - escaped;
        if width == 0 {
            first += 1;
            continue;
        }
        let close = runs[first + 1..].iter().position(|&(start, end)| end - start == width);
        // A run without a second one is text.
        first += close.map_or(1, |n| n + 2);
        spans.extend(close.map(|_| (from, runs[first - 1].0)));
    }
    spans
}

/// The path of a file or a crate that `span` is, without the lines after its `:`.
fn path_of(span: &str) -> Option<&str> {
    let (path, lines) = span.split_once(':').unwrap_or((span, ""));
    // Another path with a `/` at its end is a folder inside a crate, also with a `.` in its name.
    let is_crate = |path: &&str| path.split_once('/').is_some_and(|(folder, name)| CRATES.contains(&folder) && !name.contains('/'));
    let path = path.strip_suffix('/').filter(is_crate).unwrap_or(path);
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
    use super::super::{finish, git, git_search};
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
        let slash = page.replace("crates/eps/src/ate.rs", "crates/eps/");
        assert_eq!(hits(&[CODE, (PAGE, &slash)], &[new, (PAGE, &slash)]), on(3), "with a slash at the end");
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
        let copied = format!("{below}\n{page}");
        assert_eq!(hits(&[CODE, (PAGE, page)], &[CODE, (PAGE, &copied)]), on(5), "a copy of the line");
        assert_eq!(hits(&[CODE, (PAGE, &copied)], &[CODE, (PAGE, &copied)]), [], "a line that was there twice");
        let twice = "`crates/eps/src/gone.rs` replaces `crates/eps/src/gone.rs`.\n";
        assert_eq!(hits(&[CODE, (PAGE, twice)], &[CODE, (PAGE, twice)]), [], "a path twice on a line");
        let (repo, _, files) = repo(&[CODE], &[CODE, (PAGE, page)]);
        assert_eq!(all(repo.path(), &files).unwrap().len(), 1);
    }

    #[test]
    fn a_line_from_a_page_that_the_change_renames_is_not_new() {
        let page = "The reader is `crates/eps/src/gone.rs`.\n";
        let old = ("docs/old.md", page);
        assert_eq!(hits(&[CODE, old], &[CODE, (PAGE, page)]), []);
        assert_eq!(hits(&[CODE, old], &[CODE, (PAGE, &page.replace("reader", "writer"))]), on(1), "an edited line");
        assert_eq!(hits(&[CODE, old], &[CODE, old, (PAGE, page)]), on(1), "a page that stays");
        let second = ("docs/second.md".to_owned(), 1);
        assert_eq!(hits(&[CODE, old], &[CODE, (PAGE, page), ("docs/second.md", page)]), [second], "two pages with the line");
        let code = format!("```\n{page}```\n");
        assert_eq!(hits(&[CODE, ("docs/old.md", &code)], &[CODE, (PAGE, page)]), on(1), "from a code block of the old page");
        assert_eq!(hits(&[CODE, (PAGE, &code)], &[CODE, (PAGE, page)]), on(1), "from a code block of the same page");
        let ate = ("crates/eps/src/gone.rs", "");
        assert_eq!(hits(&[CODE, ate, old], &[CODE, (PAGE, page)]), on(1), "the change deletes the file too");
    }

    #[test]
    fn a_search_that_finds_nothing_is_no_error_and_one_that_cannot_run_is() {
        let (repo, _, _) = repo(&[CODE], &[CODE, (".gitignore", "/made.txt\n")]);
        assert_eq!(git_search(repo.path(), &["check-ignore", "--", "made.txt"]).unwrap(), "made.txt");
        assert_eq!(git_search(repo.path(), &["check-ignore", "--", "kept.txt"]).unwrap(), "");
        let failed = git_search(repo.path(), &["check-ignore", "--"]).unwrap_err();
        assert!(failed.starts_with("git check-ignore --: "), "{failed}");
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
            "`crates/eps/fixtures/v1.0/`",
            "`crates/eps/fuzz/made.txt`",
            "`src/arc.rs` and `other/arc.rs` and `../crates/eps/src/arc.rs`",
            "crates/eps/src/arc.rs",
            "\\`crates/eps/src/arc.rs`\n\\``` `crates/eps/src/arc.rs` \\``",
            "```\n`crates/eps/src/arc.rs`\n```",
            "~~~text\n`crates/eps/src/arc.rs`\n```\n`crates/eps/src/arc.rs`\n~~~",
            "````\n```\n`crates/eps/src/arc.rs`\n```\n`crates/eps/src/arc.rs`\n````",
            "> ```\n> `crates/eps/src/arc.rs`\n> ```",
            "- ```\n  `crates/eps/src/arc.rs`\n  ```",
            "Code:\n\n    `crates/eps/src/arc.rs`",
        ] {
            assert_eq!(hits(&[CODE, ignore], &[CODE, ignore, (PAGE, text)]), [], "{text}");
        }
        for text in ["- a\n\n    `crates/eps/src/arc.rs`", "> ```\n> a\n\n`crates/eps/src/arc.rs`"] {
            assert_eq!(hits(&[CODE], &[CODE, (PAGE, text)]), on(text.lines().count()), "{text}");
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
        assert_eq!(named(&format!("`{text}`")).len(), 1, "two backticks");
        assert_eq!(named(&format!("`` {text} ``")), [], "backticks in the code");
        assert_eq!(named(&format!("a `` in {text}")).len(), 1, "after backticks that nothing closes");
        assert_eq!(named("a ` in crates/eps/src/ate.rs"), [], "a backtick that nothing closes");
        let failed = finish(&since(repo.path(), &tree, &files).unwrap(), 0, 1, "main").unwrap_err();
        assert!(failed.contains("docs/page.md:1: [stale-path]: `crates/eps/src/ate.rs`") && failed.contains("where the file is now"), "{failed}");
    }
}
