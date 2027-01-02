//! The `short-row` rule: a message row of a translation catalog that is one or two common words.
//!
//! The interface translates the values in the placeholders of a message too. With the row
//! `@msg<tab>comments<tab>…`, a style or a layer that a user named `comments` is translated in every message that
//! shows its name without quotes. A row with a context of its own, such as `word-story`, is used only where the
//! code asks for it.
//!
//! The rule reads the `@msg` rows without a placeholder whose English text is one or two words in lowercase. It
//! leaves out a text with one of the words in [`WRONG`], such as `missing color`: it says what is wrong, and is
//! no likely name. A change is reported when it adds the row to a catalog and no catalog had the text before.
//!
//! `cargo xtask test-lint --all` lists every such row. To keep one, write the line
//! `# test-lint: allow short-row <reason>` above it.

use std::collections::HashSet;
use std::path::Path;

use super::catalog_rows::{is_catalog, lines_of, row};
use super::{ALLOW, Hit, Rule, git, parallel, read_small, texts_at};

/// The words of a text that says what is wrong.
const WRONG: [&str; 15] = [
    "bad",
    "canceled",
    "damaged",
    "empty",
    "failed",
    "invalid",
    "missing",
    "needs",
    "no",
    "not",
    "nothing",
    "unexpected",
    "unknown",
    "unreadable",
    "unterminated",
];

/// The short rows that the change since `base` adds. `files` are the files of the work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let list = git(root, &["diff", "--name-only", "-z", "--no-renames", base, "--", "*.tsv"])?;
    let added = git(root, &["ls-files", "-z", "--others", "--exclude-standard", "--", "*.tsv"])?;
    let changed: HashSet<&str> = list.split('\0').chain(added.split('\0')).collect();
    let changed: Vec<&String> = files.iter().filter(|path| is_catalog(path) && changed.contains(path.as_str())).collect();
    let mut found = in_files(root, &changed);
    if found.is_empty() {
        return Ok(vec![]);
    }
    // A row that a catalog of `base` has is a text that the app already has. The change can rename or delete that
    // catalog, so the paths come from `base`.
    let list = git(root, &["ls-tree", "-r", "-z", "--name-only", base])?;
    let catalogs: Vec<String> = list.split('\0').filter(|path| is_catalog(path)).map(str::to_owned).collect();
    let before = texts_at(root, base, &catalogs)?;
    let known: HashSet<String> = before.values().flat_map(|text| every_short_row(text)).map(|(_, english, _)| english).collect();
    found.retain(|(_, english)| !known.contains(english));
    Ok(found.into_iter().map(|(hit, _)| hit).collect())
}

/// Every short row of the catalogs among `files`.
pub(super) fn all(root: &Path, files: &[String]) -> Vec<Hit> {
    let catalogs: Vec<&String> = files.iter().filter(|path| is_catalog(path)).collect();
    in_files(root, &catalogs).into_iter().map(|(hit, _)| hit).collect()
}

/// A hit for each short row of `catalogs`, with its English text.
fn in_files(root: &Path, catalogs: &[&String]) -> Vec<(Hit, String)> {
    let of_file = |path: &&String| {
        let rows = short_rows(&read_small(root, path).unwrap_or_default());
        rows.into_iter().map(|(line, english)| (hit(path, line, &english), english)).collect::<Vec<_>>()
    };
    parallel::map(catalogs, of_file).into_iter().flatten().collect()
}

fn hit(path: &str, line: usize, english: &str) -> Hit {
    let note = format!("the message `{english}` also translates a name that a user gave");
    let (rule, test) = (Rule::ShortRow, String::new());
    Hit { path: path.to_owned(), line, rule, test, note, first: line, last: line, gates: vec![], report_only: false, column: 0 }
}

/// The line and the English text of each short row of a catalog without a reason above it.
fn short_rows(text: &str) -> Vec<(usize, String)> {
    every_short_row(text).into_iter().filter(|(.., has_reason)| !has_reason).map(|(line, english, _)| (line, english)).collect()
}

/// The line and the English text of each short row of a catalog, and whether a reason is above it.
fn every_short_row(text: &str) -> Vec<(usize, String, bool)> {
    let allow = format!("{ALLOW}{} ", Rule::ShortRow.id());
    let mut allowed = false;
    let mut found = vec![];
    for (n, line) in lines_of(text).enumerate() {
        let has_reason = line.starts_with('#') && line.split_once(&allow).is_some_and(|(_, reason)| !reason.trim().is_empty());
        let above = std::mem::replace(&mut allowed, has_reason);
        if !line.starts_with("@msg\t") {
            continue;
        }
        if let Some(((_, english), _)) = row(line).filter(|((_, english), _)| is_short(english)) {
            found.push((n + 1, english, above));
        }
    }
    found
}

/// Whether the text is one or two words in lowercase that do not say what is wrong.
fn is_short(text: &str) -> bool {
    let words: Vec<&str> = text.split(' ').collect();
    words.len() <= 2
        && words.iter().all(|word| !word.is_empty() && word.bytes().all(|c| c.is_ascii_lowercase()))
        && !words.iter().any(|word| WRONG.contains(word))
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git};
    use super::{all, short_rows, since};

    const DE: &str = "crates/ui-egui/src/i18n/de.tsv";
    const LO: &str = "crates/ui-egui/src/i18n/lo.tsv";

    /// The files and the lines of the hits when the files of `base` change to those of `work`, and the report.
    fn hits(base: &[(&str, &str)], work: &[(&str, &str)]) -> (Vec<(String, usize)>, String) {
        hits_without(base, &[], work)
    }

    /// The same as [`hits`], when the change also deletes the files `gone` of `base`.
    fn hits_without(base: &[(&str, &str)], gone: &[&str], work: &[(&str, &str)]) -> (Vec<(String, usize)>, String) {
        let repo = tempfile::Builder::new().prefix("test-lint-short-row-").tempdir().unwrap();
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
        gone.iter().for_each(|path| std::fs::remove_file(root.join(path)).unwrap());
        write(work);
        let files = crate::repo_files(root).unwrap();
        let found = since(root, &tree, &files).unwrap();
        assert!(all(root, &files).len() >= found.len());
        let report = finish(&found, 0, 1, "main").err().unwrap_or_default();
        (found.into_iter().map(|hit| (hit.path, hit.line)).collect(), report)
    }

    #[test]
    fn a_new_row_of_one_or_two_words_is_reported() {
        let old = "@msg\tthe end\tdas Ende\n";
        let new = "@msg\tthe end\tdas Ende\n@msg\tcomments\tKommentare\n@msg\ttext boxes\tTextfelder\n";
        let (found, report) = hits(&[(DE, old)], &[(DE, new)]);
        assert_eq!(found, [(DE.to_owned(), 2), (DE.to_owned(), 3)], "the row that was there does not count");
        assert!(report.contains("[short-row]") && report.contains("context"), "{report}");
        // A new catalog that Git does not have yet.
        assert_eq!(hits(&[(DE, old)], &[(LO, new)]).0, [(LO.to_owned(), 2), (LO.to_owned(), 3)]);
    }

    #[test]
    fn the_translation_of_a_text_that_another_catalog_has_is_not_reported() {
        let de = "@msg\tcomments\tKommentare\n";
        assert_eq!(hits(&[(DE, de), (LO, "")], &[(LO, "@msg\tcomments\tຄຳເຫັນ\n")]).0, []);
        let kept = format!("# test-lint: allow short-row the code quotes each name\n{de}");
        assert_eq!(hits(&[(DE, &kept), (LO, "")], &[(LO, "@msg\tcomments\tຄຳເຫັນ\n")]).0, [], "the other catalog gives a reason");
        assert_eq!(hits(&[(DE, de)], &[("crates/x/words.tsv", "@msg\tstyles\tStile\n")]).0, [], "no catalog");
    }

    #[test]
    fn a_row_of_a_catalog_that_the_change_renames_or_deletes_is_not_new() {
        let de = "@msg\tcomments\tKommentare\n";
        let more = format!("{de}@msg\tstyles\tStile\n");
        assert_eq!(hits_without(&[(DE, de)], &[DE], &[(LO, &more)]).0, [(LO.to_owned(), 2)], "renamed, with one new row");
        assert_eq!(hits_without(&[(DE, de), (LO, "")], &[DE], &[(LO, de)]).0, [], "moved into a catalog that stays");
        let words = "crates/x/words.tsv";
        assert_eq!(hits_without(&[(words, de)], &[words], &[(LO, de)]).0, [(LO.to_owned(), 1)], "the deleted file is no catalog");
    }

    #[test]
    fn only_short_message_rows_without_a_reason_count() {
        for (row, count) in [
            ("@msg\tcomments\tKommentare", 1),
            ("\u{feff}@msg\tcomments\tKommentare\r\n", 1),
            ("@msg\tlist numbers\tNummern", 1),
            ("word-story\tcomments\tKommentare", 0),
            ("\tcomments\tKommentare", 0),
            ("@msg\tlist numbers and bullets\tNummern", 0),
            ("@msg\tComments\tKommentare", 0),
            ("@msg\t{n} comments\t{n} Kommentare", 0),
            ("@msg\tmissing color\tFarbe fehlt", 0),
            ("# test-lint: allow short-row the code quotes each name\n@msg\tcomments\tKommentare", 0),
            ("# test-lint: allow short-row\n@msg\tcomments\tKommentare", 1),
            ("# test-lint: allow short-row only the next line\n@msg\tthe end of it\tEnde\n@msg\tcomments\tKommentare", 1),
        ] {
            assert_eq!(short_rows(row).len(), count, "{row}");
        }
    }
}
