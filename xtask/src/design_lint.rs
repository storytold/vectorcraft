//! `cargo xtask design-lint`: the syntax half of the suite's design lint (`craft-design-lint` in craft-libs) over the
//! interface's sources.
//!
//! It reads the folders that `xtask/design-lint.toml` names for literal sizes, named colour constants, changes to
//! egui's style and the other rules of the crate's README, and holds the count of each file and rule at the one in
//! `xtask/design-lint.baseline.toml`. A count may fall and never rise: new code takes its sizes and colours from the
//! theme's tokens, or marks content that is not chrome with `// design: allow(<reason>)`. Test code is not counted.
//!
//! Both files are in `xtask/`, so a change that records a lower count is a change to this crate for CI's test
//! selection, not a file outside every crate, which would run every group.
//!
//! The other half, the `clippy.toml` entries that refuse stock egui widgets, is not checked here: the file does not
//! carry the whole generated block yet (#17142).

use std::collections::BTreeMap;
use std::path::Path;

use craft_design_lint::{Baseline, Config, Report, check, is_test_source};

/// What the check reads, from the workspace root. Its `paths` are from the workspace root too.
const CONFIG: &str = "xtask/design-lint.toml";
/// The finding counts the sources had when the check was added, or when they last fell.
const BASELINE: &str = "xtask/design-lint.baseline.toml";
/// The first lines of the baseline file.
const HEADER: &str = "\
# The design-lint findings of the interface's sources, per file and rule (`cargo xtask design-lint`).
# A count may fall and never rise. `cargo xtask design-lint --list` prints the findings, and `--write` records
# lower counts: it refuses when a rule has more findings than this file records.
";
/// The checker's own command for recording lower counts, which its hint names, and this repository's.
const CHECKER_WRITE: &str = "`check --write-baseline`";
const WRITE: &str = "`cargo xtask design-lint --write`";
/// The rule id of a file the checker could not parse.
const PARSE: &str = "parse";

/// Runs the check, or with `--list` prints every finding, or with `--write` records lower counts.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let config = Config::load(&root.join(CONFIG)).map_err(|e| e.to_string())?;
    let report = shipped(check(&config, root).map_err(|e| e.to_string())?);
    let baseline = root.join(BASELINE);
    match args {
        [] => {
            let result = Baseline::load(&baseline).map_err(|e| e.to_string())?.check(&report);
            print!("{}", result.render().replace(CHECKER_WRITE, WRITE));
            if result.exit_code() == 0 { Ok(()) } else { Err(format!("design-lint findings above {BASELINE}")) }
        }
        ["--list"] => {
            print!("{}", report.render_with_table());
            Ok(())
        }
        ["--write"] => {
            let recorded = Baseline::load(&baseline).map_err(|e| e.to_string())?;
            let lowered = lowered_baseline(&recorded, &report).map_err(|why| format!("{why}\n{BASELINE} is unchanged"))?;
            std::fs::write(&baseline, lowered.to_toml_with_header(HEADER)).map_err(|e| format!("{}: {e}", baseline.display()))?;
            println!("wrote {BASELINE}: {}", report.summary_line());
            Ok(())
        }
        _ => Err(format!("`design-lint` takes --list or --write, got `{}`", args.join(" "))),
    }
}

/// `report` without the findings of test code the checker reads as shipped code: a `tests_*.rs` module, which is
/// under `#[cfg(test)]` where it is declared, and a `testing` folder. An `[[exempt]]` entry for each would fail as
/// unused as soon as its module has no finding.
fn shipped(mut report: Report) -> Report {
    report.findings.retain(|f| !is_test_source(&f.path));
    report
}

/// The baseline `--write` may record: the counts of `report`, when every file parses and no rule has more findings
/// in total than `recorded` holds. A file that does not parse would drop its counts, and a rise is a finding to
/// remove. Code that moves to another file keeps the rule's total, so it is recorded.
fn lowered_baseline(recorded: &Baseline, report: &Report) -> Result<Baseline, String> {
    let unparsed: Vec<String> = report.findings.iter().filter(|f| f.rule == PARSE).map(ToString::to_string).collect();
    if !unparsed.is_empty() {
        return Err(format!("{}\na file does not parse, so its counts would be lost", unparsed.join("\n")));
    }
    let now = Baseline::from_report(report);
    let before = rule_totals(recorded);
    let rises: Vec<String> = rule_totals(&now)
        .into_iter()
        .filter_map(|(rule, n)| {
            let held = before.get(rule).copied().unwrap_or(0);
            (n > held).then(|| format!("[{rule}] {n} findings, {held} recorded"))
        })
        .collect();
    if rises.is_empty() { Ok(now) } else { Err(format!("{}\n--write records lower counts only: remove the new findings", rises.join("\n"))) }
}

/// The findings of each rule over every file of `baseline`.
fn rule_totals(baseline: &Baseline) -> BTreeMap<&str, usize> {
    let mut totals = BTreeMap::new();
    for (_, rule, n) in baseline.counts() {
        *totals.entry(rule).or_default() += n;
    }
    totals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function with one literal size, which `literal-size/vec2` reports.
    const SIZED: &str = "fn size() -> egui::Vec2 { egui::vec2(600.0, 400.0) }\n";
    const RULE: &str = "literal-size/vec2";

    /// A workspace root whose config names `src`, with `files` in it and `recorded` as its baseline.
    fn workspace(files: &[(&str, &str)], recorded: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        put(root.path(), CONFIG, "[lint]\npaths = [\"src\"]\ninclude-tests = false\ndeny-unused = true\n");
        put(root.path(), BASELINE, recorded);
        for (file, text) in files {
            put(root.path(), file, text);
        }
        root
    }

    fn put(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn recorded(root: &Path) -> Baseline {
        Baseline::load(&root.join(BASELINE)).unwrap()
    }

    #[test]
    fn a_literal_size_in_a_test_module_is_not_counted() {
        let root = workspace(&[("src/panels/tests_sizes.rs", SIZED), ("src/testing/kit.rs", SIZED)], "");
        assert_eq!(run(root.path(), &[]), Ok(()));
        // The same function in a shipped file is a finding the empty baseline does not hold.
        put(root.path(), "src/panels/sizes.rs", SIZED);
        assert!(run(root.path(), &[]).is_err());
    }

    #[test]
    fn write_records_a_fall_or_a_move_and_refuses_a_rise_or_a_file_that_does_not_parse() {
        let two = format!("{SIZED}{}", SIZED.replace("size", "other"));
        let root = workspace(&[("src/a.rs", &two)], &format!("[\"src/a.rs\"]\n\"{RULE}\" = 2\n"));
        let root = root.path();

        put(root, "src/b.rs", SIZED);
        assert!(run(root, &["--write"]).is_err());
        assert_eq!((recorded(root).count("src/a.rs", RULE), recorded(root).count("src/b.rs", RULE)), (2, 0));

        put(root, "src/b.rs", "<<<<<<< HEAD\n");
        assert!(run(root, &["--write"]).is_err());
        assert_eq!(recorded(root).count("src/a.rs", RULE), 2);

        // One of the two functions moves to the other file: the rule's total is unchanged.
        put(root, "src/a.rs", SIZED);
        put(root, "src/b.rs", SIZED);
        assert_eq!(run(root, &["--write"]), Ok(()));
        assert_eq!((recorded(root).count("src/a.rs", RULE), recorded(root).count("src/b.rs", RULE)), (1, 1));

        put(root, "src/b.rs", "");
        assert_eq!(run(root, &["--write"]), Ok(()));
        assert_eq!((recorded(root).count("src/a.rs", RULE), recorded(root).count("src/b.rs", RULE)), (1, 0));
    }
}
