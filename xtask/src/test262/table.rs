//! The table of the conformance runs that fail, `xtask/test262-failures.txt`, and its comparison with a run.
//!
//! `vectorcraft-js`'s `test262` tests write a report for each group of tests: a first line that has the
//! numbers of runs that passed and failed, and a line for each run that failed. The table has the number
//! of runs of each report and the number of runs that fail in each folder of the suite. The number of runs
//! falls when a test that ran is skipped.
//!
//! The table has numbers and no names of tests, so it does not show that one run of a folder passes now
//! and another one fails.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The table's path in the repository.
pub const TABLE: &str = "xtask/test262-failures.txt";

/// The first lines of the table.
const HEAD: &str = "\
# The runs of the JavaScript conformance tests that fail. `cargo xtask test262` compares its run with these
# numbers and fails when they differ. `cargo xtask test262 --update` writes this file from its run.
#
# The line of a report has the number of runs of its tests, also of those that pass. Most tests run twice, as
# sloppy and as strict code. The lines below it have the number of runs that fail in a folder of the suite.
# A folder without a line has none.
";

/// How many folders of a report the message shows when more runs fail in them.
const FOLDERS_SHOWN: usize = 10;

/// How many failing runs of such a folder the message shows beyond the folder's number in the table. The runs
/// that the table counts can come first in the report, so a shorter list could have only those.
const RUNS_SHOWN: usize = 20;

/// How many characters the message shows of a run, whose line ends with what the test threw.
const LINE_SHOWN: usize = 300;

/// The numbers of one report.
#[derive(Debug, PartialEq)]
struct Report {
    /// The runs of the report's tests, also of those that passed.
    runs: usize,
    /// The runs that failed in each folder of the suite that has any.
    failing: BTreeMap<String, usize>,
    /// The report's line for each run that failed. The table does not have them.
    lines: Vec<String>,
}

/// Reports by name: those of the table, or those of a run.
type Reports = BTreeMap<String, Report>;

/// Compares the reports in `dir`, which has the files of one run, with the table in the file `path` and
/// fails when their numbers differ. With `update` it writes the table from the reports.
pub fn check(path: &Path, dir: &Path, update: bool) -> Result<(), String> {
    let run = read_reports(dir)?;
    if run.is_empty() {
        return Err(format!("the tests wrote no report in {}", dir.display()));
    }
    if update {
        std::fs::write(path, written(&run)).map_err(|e| format!("{TABLE}: {e}"))?;
        println!("test262: wrote {TABLE} from the reports in {}", dir.display());
        return Ok(());
    }
    let table = std::fs::read_to_string(path).map_err(|e| format!("{TABLE}: {e}")).and_then(|text| read_table(&text))?;
    let (worse, better) = compare(&table, &run);
    if worse.is_empty() && better.is_empty() {
        println!("test262: the numbers of the {} reports are those of {TABLE}", run.len());
        return Ok(());
    }
    Err(format!("{}\nThe reports are in {}.", difference(&worse, &better), dir.display()))
}

/// The error for a run that differs from the table: what is worse, what is better, and what to do.
fn difference(worse: &[String], better: &[String]) -> String {
    let mut message = String::new();
    if !worse.is_empty() {
        message.push_str(&format!("more conformance runs fail than {TABLE} has, or tests that ran are skipped:\n  {}\n", worse.join("\n  ")));
    }
    if !better.is_empty() {
        message.push_str(&format!("fewer conformance runs fail than {TABLE} has, or more tests run:\n  {}\n", better.join("\n  ")));
    }
    if worse.is_empty() {
        message.push_str("Write these numbers to the table with `cargo xtask test262 --update`.");
    } else {
        message.push_str(
            "Fix what is worse. `cargo xtask test262 --update` writes all of these numbers to the table, so run it only when you expect every one of them.",
        );
    }
    message
}

/// Reads the files in `dir`, each a report.
fn read_reports(dir: &Path) -> Result<Reports, String> {
    let failed = |e: std::io::Error| format!("cannot read {}: {e}", dir.display());
    let mut reports = Reports::new();
    for entry in std::fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let path = entry.path();
        let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let report = read_report(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        reports.insert(entry.file_name().to_string_lossy().into_owned(), report);
    }
    Ok(reports)
}

/// Reads a report of the tests.
fn read_report(text: &str) -> Result<Report, String> {
    let mut lines = text.lines();
    let counts = lines.next().and_then(|first| {
        let (passed, failed) = first.strip_prefix("# ")?.strip_suffix(" failed")?.split_once(" runs passed, ")?;
        Some((passed.parse::<usize>().ok()?, failed.parse::<usize>().ok()?))
    });
    let (passed, failed) = counts.ok_or("the first line does not have the numbers of runs that passed and failed")?;
    let lines: Vec<String> = lines.filter(|line| line.starts_with("test/")).map(str::to_owned).collect();
    if lines.len() != failed {
        return Err(format!("the first line counts {failed} failed, and the report lists {}", lines.len()));
    }
    let mut failing = BTreeMap::new();
    for line in &lines {
        *failing.entry(folder_of(line).to_owned()).or_insert(0) += 1;
    }
    Ok(Report { runs: passed + failed, failing, lines })
}

/// The folder of the test that a report's line is about: `test/a/b` for `test/a/b/c.js (strict): …`.
fn folder_of(line: &str) -> &str {
    let test = line.split_once(".js").map_or(line, |(test, _)| test);
    test.rsplit_once('/').map_or(test, |(folder, _)| folder)
}

/// Reads the table.
fn read_table(text: &str) -> Result<Reports, String> {
    let mut table = Reports::new();
    let mut name = "";
    for (i, line) in text.lines().enumerate().filter(|(_, line)| !line.is_empty() && !line.starts_with('#')) {
        let wrong = |what: &str| format!("{TABLE}:{}: {what}", i + 1);
        let row = line.trim().rsplit_once(": ").and_then(|(key, number)| Some((key, number.parse::<usize>().ok()?)));
        let (key, number) = row.ok_or_else(|| wrong("the line is not a name, a colon and a number"))?;
        let repeated = if line.starts_with(' ') {
            let report = table.get_mut(name).ok_or_else(|| wrong("a folder comes before the first report"))?;
            if number == 0 {
                return Err(wrong("a folder in which no run fails has no line"));
            }
            report.failing.insert(key.to_owned(), number).is_some()
        } else {
            name = key;
            table.insert(key.to_owned(), Report { runs: number, failing: BTreeMap::new(), lines: Vec::new() }).is_some()
        };
        if repeated {
            return Err(wrong(&format!("{key} has two lines")));
        }
    }
    Ok(table)
}

/// The table with the numbers of `reports`.
fn written(reports: &Reports) -> String {
    let mut text = HEAD.to_owned();
    for (name, report) in reports {
        text.push_str(&format!("\n{name}: {}\n", report.runs));
        for (folder, failing) in &report.failing {
            text.push_str(&format!("  {folder}: {failing}\n"));
        }
    }
    text
}

/// What is worse in `run` than in `table`, so more runs that fail and fewer runs, and what is better.
fn compare(table: &Reports, run: &Reports) -> (Vec<String>, Vec<String>) {
    let (mut worse, mut better) = (Vec::new(), Vec::new());
    let names: BTreeSet<&String> = table.keys().chain(run.keys()).collect();
    for name in names {
        let (was, is) = match (table.get(name), run.get(name)) {
            (Some(was), Some(is)) => (was, is),
            (_, None) => {
                worse.push(format!("{name}: the tests did not write this report"));
                continue;
            }
            (None, _) => {
                better.push(format!("{name}: the table does not have this report"));
                continue;
            }
        };
        let runs = format!("{name}: {} runs, {} in the table", is.runs, was.runs);
        match is.runs.cmp(&was.runs) {
            Ordering::Less => worse.push(runs),
            Ordering::Greater => better.push(runs),
            Ordering::Equal => {}
        }
        let (mut more, fewer): (Vec<_>, Vec<_>) = changed_folders(was, is).into_iter().partition(|(was, _, is)| is > was);
        // By the number in the table: in a folder that has none there, each run that fails is new.
        more.sort_unstable();
        for &(was, folder, now) in more.iter().take(FOLDERS_SHOWN) {
            worse.push(format!("{name}: {folder}: {now} failing, {was} in the table{}", runs_shown(&is.lines, folder, was)));
        }
        if more.len() > FOLDERS_SHOWN {
            worse.push(format!("{name}: folders with more failing runs that are not listed: {}", more.len() - FOLDERS_SHOWN));
        }
        better.extend(fewer.iter().map(|(was, folder, now)| format!("{name}: {folder}: {now} failing, {was} in the table")));
    }
    (worse, better)
}

/// The folders whose number of failing runs differs, each with its number in `was` before it and the one in
/// `is` after it.
fn changed_folders<'a>(was: &'a Report, is: &'a Report) -> Vec<(usize, &'a str, usize)> {
    let failing = |report: &Report, folder: &str| report.failing.get(folder).copied().unwrap_or(0);
    let folders: BTreeSet<&str> = was.failing.keys().chain(is.failing.keys()).map(String::as_str).collect();
    folders.into_iter().map(|folder| (failing(was, folder), folder, failing(is, folder))).filter(|(was, _, is)| was != is).collect()
}

/// The first `was + RUNS_SHOWN` of `lines` that are about tests in `folder`, each on a line of its own. The
/// table has `was` runs for the folder.
fn runs_shown(lines: &[String], folder: &str, was: usize) -> String {
    let limit = was + RUNS_SHOWN;
    let lines: Vec<&String> = lines.iter().filter(|line| folder_of(line) == folder).collect();
    let mut text = String::new();
    for line in lines.iter().take(limit) {
        text.push_str("\n    ");
        text.extend(line.chars().take(LINE_SHOWN));
    }
    if lines.len() > limit {
        text.push_str(&format!("\n    and {} more", lines.len() - limit));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root;

    /// A run with one report, whose first line has the numbers of `lines` and of `passed` other runs.
    fn run_of(passed: usize, lines: &[&str]) -> Reports {
        let text = format!("# {passed} runs passed, {} failed\n# a group\n{}\n", lines.len(), lines.join("\n"));
        BTreeMap::from([("run-failures.txt".to_owned(), read_report(&text).unwrap())])
    }

    const TWO_IN_A: [&str; 2] = ["test/a/1.js (sloppy): Thrown: x", "test/a/1.js (strict): Thrown: x"];

    fn table_of(run: &Reports) -> Reports {
        read_table(&written(run)).unwrap()
    }

    #[test]
    fn the_table_is_as_update_writes_it() {
        let text = std::fs::read_to_string(root().join(TABLE)).unwrap().replace("\r\n", "\n");
        assert_eq!(written(&read_table(&text).unwrap()), text, "`cargo xtask test262 --update` writes {TABLE}");
    }

    #[test]
    fn a_run_with_the_numbers_of_the_table_passes() {
        let run = run_of(8, &TWO_IN_A);
        let table = table_of(&run);
        assert_eq!(table["run-failures.txt"], Report { runs: 10, failing: BTreeMap::from([("test/a".to_owned(), 2)]), lines: Vec::new() });
        assert_eq!(compare(&table, &run), (Vec::new(), Vec::new()));
    }

    #[test]
    fn more_failing_runs_name_the_report_the_folder_and_the_runs() {
        let table = table_of(&run_of(8, &TWO_IN_A));
        let run = run_of(6, &[TWO_IN_A[0], TWO_IN_A[1], "test/a/2.js (sloppy): Thrown: y", "test/b/c/3.js: PANIC"]);
        let (worse, better) = compare(&table, &run);
        // The folder without failing runs in the table comes first.
        assert_eq!(
            worse,
            [
                "run-failures.txt: test/b/c: 1 failing, 0 in the table\n    test/b/c/3.js: PANIC",
                "run-failures.txt: test/a: 3 failing, 2 in the table\n    test/a/1.js (sloppy): Thrown: x\n    \
                 test/a/1.js (strict): Thrown: x\n    test/a/2.js (sloppy): Thrown: y",
            ]
        );
        assert_eq!(better, [""; 0]);
    }

    #[test]
    fn fewer_failing_runs_ask_for_a_lower_number() {
        let table = table_of(&run_of(8, &TWO_IN_A));
        let better = |run: &Reports| {
            let (worse, better) = compare(&table, run);
            assert_eq!(worse, [""; 0]);
            better
        };
        assert_eq!(better(&run_of(9, &TWO_IN_A[..1])), ["run-failures.txt: test/a: 1 failing, 2 in the table"]);
        assert_eq!(better(&run_of(10, &[])), ["run-failures.txt: test/a: 0 failing, 2 in the table"]);
    }

    #[test]
    fn tests_that_are_skipped_are_worse_when_fewer_runs_fail_too() {
        let table = table_of(&run_of(8, &TWO_IN_A));
        let (worse, better) = compare(&table, &run_of(6, &[]));
        assert_eq!(worse, ["run-failures.txt: 6 runs, 10 in the table"]);
        assert_eq!(better, ["run-failures.txt: test/a: 0 failing, 2 in the table"]);
        assert_eq!(compare(&table, &run_of(9, &TWO_IN_A)), (Vec::new(), vec!["run-failures.txt: 11 runs, 10 in the table".to_owned()]));
    }

    #[test]
    fn a_report_only_one_side_has_is_named() {
        let (run, none) = (run_of(8, &TWO_IN_A), Reports::new());
        assert_eq!(compare(&table_of(&run), &none), (vec!["run-failures.txt: the tests did not write this report".to_owned()], Vec::new()));
        assert_eq!(compare(&none, &run), (Vec::new(), vec!["run-failures.txt: the table does not have this report".to_owned()]));
    }

    #[test]
    fn the_written_table_has_the_numbers_of_the_run() {
        assert_eq!(written(&run_of(8, &TWO_IN_A)), format!("{HEAD}\nrun-failures.txt: 10\n  test/a: 2\n"));
    }

    #[test]
    fn difference_recommends_updating_only_when_nothing_is_worse() {
        let worse = ["one more failure".to_owned(), "one fewer run".to_owned()];
        let better = ["one fewer failure".to_owned(), "one more run".to_owned()];
        let worse_lines = format!("more conformance runs fail than {TABLE} has, or tests that ran are skipped:\n  one more failure\n  one fewer run");
        let better_lines = format!("fewer conformance runs fail than {TABLE} has, or more tests run:\n  one fewer failure\n  one more run");
        let fix = "Fix what is worse. `cargo xtask test262 --update` writes all of these numbers to the table, \
                   so run it only when you expect every one of them.";
        let update = "Write these numbers to the table with `cargo xtask test262 --update`.";
        assert_eq!(difference(&worse, &[]), format!("{worse_lines}\n{fix}"));
        assert_eq!(difference(&[], &better), format!("{better_lines}\n{update}"));
        assert_eq!(difference(&worse, &better), format!("{worse_lines}\n{better_lines}\n{fix}"));
    }

    #[test]
    fn a_new_failure_at_the_end_of_a_long_list_is_shown() {
        let was = RUNS_SHOWN + 1;
        let lines: Vec<String> = (0..was).map(|i| format!("test/a/{i}.js: x")).collect();
        let mut lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let table = table_of(&run_of(1, &lines));
        lines.push("test/a/new.js: Thrown: y");
        let (worse, better) = compare(&table, &run_of(0, &lines));
        assert_eq!(better, [""; 0]);
        assert_eq!(worse.len(), 1);
        let shown: Vec<&str> = worse[0].lines().collect();
        assert_eq!(shown.len(), RUNS_SHOWN + 3);
        assert_eq!(shown.last().copied(), Some("    test/a/new.js: Thrown: y"));
    }

    #[test]
    fn a_long_list_ends_with_what_is_left_out() {
        let long = format!("test/0/a.js: {}", "é".repeat(LINE_SHOWN));
        let mut lines: Vec<String> = (0..RUNS_SHOWN + 2).map(|i| format!("test/0/{i}.js: x")).collect();
        lines[0] = long;
        lines.extend((1..FOLDERS_SHOWN + 3).map(|i| format!("test/{i}/a.js: x")));
        let run = run_of(0, &lines.iter().map(String::as_str).collect::<Vec<_>>());
        let table = read_table(&format!("run-failures.txt: {}", lines.len())).unwrap();
        let (worse, _) = compare(&table, &run);
        assert_eq!(worse.len(), FOLDERS_SHOWN + 1);
        assert_eq!(worse[FOLDERS_SHOWN], "run-failures.txt: folders with more failing runs that are not listed: 3");
        let first: Vec<&str> = worse[0].lines().collect();
        assert_eq!(first.len(), RUNS_SHOWN + 2);
        assert_eq!(first[1].trim_start().chars().count(), LINE_SHOWN);
        assert_eq!(first[RUNS_SHOWN + 1], "    and 2 more");
    }

    #[test]
    fn a_report_whose_numbers_are_not_those_of_its_lines_is_refused() {
        let refused = |text: &str| read_report(text).unwrap_err();
        assert_eq!(refused("# 3 runs passed, 2 failed\ntest/a.js: x\n"), "the first line counts 2 failed, and the report lists 1");
        for text in ["", "test/a.js: x\n", "# 3 runs passed\n", "# x runs passed, 0 failed\n"] {
            assert_eq!(refused(text), "the first line does not have the numbers of runs that passed and failed", "{text:?}");
        }
    }

    #[test]
    fn a_table_that_a_merge_left_wrong_is_refused_with_the_line() {
        let refused = |text: &str| read_table(text).unwrap_err();
        let table = "# x\na-failures.txt: 10\n  test/a: 2\n";
        assert_eq!(refused(&format!("{table}  test/a: 3\n")), format!("{TABLE}:4: test/a has two lines"));
        assert_eq!(refused(&format!("{table}a-failures.txt: 9\n")), format!("{TABLE}:4: a-failures.txt has two lines"));
        assert_eq!(refused(&format!("{table}=======\n")), format!("{TABLE}:4: the line is not a name, a colon and a number"));
        assert_eq!(refused(&format!("{table}  test/b: 0\n")), format!("{TABLE}:4: a folder in which no run fails has no line"));
        assert_eq!(refused("  test/a: 2\n"), format!("{TABLE}:1: a folder comes before the first report"));
    }

    #[test]
    fn update_writes_the_table_and_a_run_without_it_only_compares() {
        let dir = tempfile::tempdir().unwrap();
        let (table, reports) = (dir.path().join("table.txt"), dir.path().join("reports"));
        std::fs::create_dir(&reports).unwrap();
        let report = |passed: usize, lines: &[&str]| {
            let text = format!("# {passed} runs passed, {} failed\n{}\n", lines.len(), lines.join("\n"));
            std::fs::write(reports.join("run-failures.txt"), text).unwrap();
        };
        let in_table = || std::fs::read_to_string(&table).unwrap();

        report(8, &TWO_IN_A);
        assert_eq!(check(&table, &reports, true), Ok(()));
        assert_eq!(in_table(), format!("{HEAD}\nrun-failures.txt: 10\n  test/a: 2\n"));
        assert_eq!(check(&table, &reports, false), Ok(()));

        report(9, &TWO_IN_A[..1]);
        let better = difference(&[], &["run-failures.txt: test/a: 1 failing, 2 in the table".to_owned()]);
        assert_eq!(check(&table, &reports, false), Err(format!("{better}\nThe reports are in {}.", reports.display())));
        assert_eq!(in_table(), format!("{HEAD}\nrun-failures.txt: 10\n  test/a: 2\n"), "the table changed without --update");
        assert_eq!(check(&table, &reports, true), Ok(()));
        assert_eq!(in_table(), format!("{HEAD}\nrun-failures.txt: 10\n  test/a: 1\n"));
    }

    #[test]
    fn every_file_of_a_run_is_a_report() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check(Path::new(TABLE), dir.path(), false), Err(format!("the tests wrote no report in {}", dir.path().display())));
        std::fs::write(dir.path().join("run-failures.txt"), format!("# 8 runs passed, 2 failed\n{}\n", TWO_IN_A.join("\n"))).unwrap();
        assert_eq!(read_reports(dir.path()), Ok(run_of(8, &TWO_IN_A)));
        let cut = dir.path().join("cut-failures.txt");
        std::fs::write(&cut, "").unwrap();
        let wrong = "the first line does not have the numbers of runs that passed and failed";
        assert_eq!(read_reports(dir.path()), Err(format!("{}: {wrong}", cut.display())));
    }
}
