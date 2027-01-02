//! The JUnit report that nextest writes for a run of `cargo xtask`: how many tests ran, which failed and
//! which ended early.
//!
//! A test that cannot check something where it runs, because a font is missing or the folder takes no
//! links, prints `SKIPPED: …` and returns. nextest shows nothing of what a passing test prints, so its
//! output does not tell such a test from one that checked everything. [`Report::tell_early`] lists them
//! below the run. It fails the run when one of them misses a font that the build must have.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The report of one run, in a temporary folder of its own: two runs in a checkout do not share it.
pub struct File {
    folder: tempfile::TempDir,
}

impl File {
    pub fn new() -> Result<Self, String> {
        let bad = |e: std::io::Error| format!("the folder for nextest's report: {e}");
        let file = Self { folder: tempfile::Builder::new().prefix("vectorcraft-tests-").tempdir().map_err(bad)? };
        // A JSON string is also a TOML string.
        let path = serde_json::Value::from(file.report().to_string_lossy());
        let settings = format!("[profile.default.junit]\npath = {path}\nstore-success-output = true\nstore-failure-output = false\n");
        std::fs::write(file.settings(), settings).map_err(bad)?;
        Ok(file)
    }

    fn settings(&self) -> PathBuf {
        self.folder.path().join("nextest.toml")
    }

    fn report(&self) -> PathBuf {
        self.folder.path().join("junit.xml")
    }

    /// The arguments with which `cargo nextest run` writes the report here. Every profile inherits them.
    /// nextest reads them after .config/nextest.toml, so that file sets no `junit`.
    pub fn args(&self) -> [OsString; 2] {
        let mut settings = OsString::from("vectorcraft-xtask:");
        settings.push(self.settings());
        ["--tool-config-file".into(), settings]
    }

    /// The report; `None` when there is none, because nextest writes none for a run without tests.
    pub fn read(&self) -> Result<Option<Report>, String> {
        read(&self.report())
    }
}

/// What a nextest run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub ran: usize,
    /// How many tests passed in each crate.
    pub passed: BTreeMap<String, usize>,
    /// The names of the tests that failed.
    pub failed: Vec<String>,
    pub early: Vec<Early>,
}

/// A line in which a test that passed says that it skips something.
#[derive(Debug, PartialEq, Eq)]
pub struct Early {
    /// The test, after the crate or the integration test it is in.
    pub test: String,
    pub why: String,
}

impl Early {
    /// Whether the test misses a font of the build: one of `assets/fonts` or of the craft-fonts
    /// checkout, and not one that is installed.
    fn misses_build_font(&self) -> bool {
        ["built without", "craft-fonts", "CRAFT_FONTS_DIR"].iter().any(|words| self.why.contains(words))
    }
}

impl Report {
    /// Adds what another run did.
    pub fn add(&mut self, other: Self) {
        self.ran += other.ran;
        for (krate, count) in other.passed {
            *self.passed.entry(krate).or_default() += count;
        }
        self.failed.extend(other.failed);
        self.early.extend(other.early);
    }

    /// How many tests ended early.
    pub fn early_tests(&self) -> usize {
        self.early.iter().map(|e| &e.test).collect::<std::collections::BTreeSet<_>>().len()
    }

    /// Prints the tests that ended early. In a build that must have its fonts
    /// (`CRAFT_FONTS_REQUIRED=1`), it is an error when a test misses one.
    pub fn tell_early(&self) -> Result<(), String> {
        for line in self.early_lines() {
            eprintln!("{line}");
        }
        self.missing_fonts(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() == Ok("1"))
    }

    fn early_lines(&self) -> Vec<String> {
        if self.early.is_empty() {
            return Vec::new();
        }
        let head = format!("{} of the {} tests said that they skip something:", self.early_tests(), self.ran);
        std::iter::once(head).chain(self.early.iter().map(|e| format!("  {}: {}", e.test, e.why))).collect()
    }

    fn missing_fonts(&self, required: bool) -> Result<(), String> {
        let tests: Vec<&str> = self.early.iter().filter(|e| required && e.misses_build_font()).map(|e| e.test.as_str()).collect();
        if tests.is_empty() {
            return Ok(());
        }
        Err(format!("CRAFT_FONTS_REQUIRED is set, but the build misses a font of these tests: {}", tests.join(", ")))
    }
}

/// The largest report that is read. It holds what the passing tests print, a few hundred bytes for
/// most of them.
const MAX_REPORT: u64 = 256 * 1024 * 1024;

fn read(path: &Path) -> Result<Option<Report>, String> {
    let bad = |e: std::io::Error| format!("{}: {e}", path.display());
    let size = match std::fs::metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        found => found.map_err(bad)?.len(),
    };
    if size > MAX_REPORT {
        return Err(format!("{}: the report has {size} bytes, over the limit of {MAX_REPORT}", path.display()));
    }
    parse(&std::fs::read_to_string(path).map_err(bad)?).map(Some)
}

/// The value of the attribute `key` in the XML tag that `tag` starts with.
fn attribute<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let tag = &tag[..tag.find('>')?];
    tag.split_once(&format!(" {key}=\""))?.1.split_once('"').map(|(value, _)| value)
}

/// Reads the text of a report. Text in it is escaped, so a `<` always starts a tag.
fn parse(xml: &str) -> Result<Report, String> {
    let bad = |what: &str| format!("the JUnit report of nextest has no {what}");
    let root = xml.split_once("<testsuites").ok_or_else(|| bad("`testsuites`"))?.1;
    let ran = attribute(root, "tests").and_then(|n| n.parse().ok()).ok_or_else(|| bad("number of tests"))?;
    let mut report = Report { ran, ..Report::default() };
    for case in root.split("<testcase").skip(1) {
        // A test that passed on a later try has a `flakyFailure`.
        let case = case.split("</testcase>").next().unwrap_or(case);
        let name = attribute(case, "name").ok_or_else(|| bad("name for a test"))?;
        if case.contains("<failure") || case.contains("<error") {
            report.failed.push(name.to_owned());
            continue;
        }
        // The crate, and `::` with the name of an integration test or a binary behind it.
        let program = attribute(case, "classname");
        let krate = program.unwrap_or_default().split("::").next().unwrap_or_default();
        *report.passed.entry(krate.to_owned()).or_default() += 1;
        let test = program.map_or_else(|| name.to_owned(), |program| format!("{program} {name}"));
        for why in ["system-out", "system-err"].iter().flat_map(|tag| skips(case, tag)) {
            report.early.push(Early { test: test.clone(), why });
        }
    }
    Ok(report)
}

/// The lines in the elements `tag` of `case` in which the test says that it skips something.
fn skips(case: &str, tag: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for text in case.split(&format!("<{tag}>")).skip(1) {
        let text = text.split_once("</").map_or(text, |(text, _)| text);
        for line in text.lines().filter(|line| says_skip(line)) {
            let line = unescape(line.trim());
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    lines
}

/// Whether one of the words of `line` is `skipped` or `skipping`, in any case, with or without a colon
/// behind it. A number before it, or after it without a colon, is the count of a test that ran:
/// `Skipped 3 modules`. After a colon comes the reason, which can start with a number.
fn says_skip(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    let counts = |at: Option<usize>| at.and_then(|at| words.get(at)).is_some_and(|word| word.starts_with(|c: char| c.is_ascii_digit()));
    words.iter().enumerate().any(|(at, word)| {
        let (word, reason) = word.strip_suffix(':').map_or((*word, false), |word| (word, true));
        let says = ["skipped", "skipping"].iter().any(|skip| word.eq_ignore_ascii_case(skip));
        says && !counts(at.checked_sub(1)) && (reason || !counts(Some(at + 1)))
    })
}

/// `text` with the five named entities of XML replaced; `&amp;` is last, because what it stands for
/// starts no entity.
fn unescape(text: &str) -> String {
    [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
        .iter()
        .fold(text.to_owned(), |text, (entity, character)| text.replace(entity, character))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="1206" failures="2" errors="0" uuid="u" time="1.0">
    <testsuite name="shape" tests="1206" disabled="0" errors="0" failures="2">
        <testcase name="a::passes" classname="shape" time="0.1">
            <system-out>
running 1 test
test a::passes ... ok
</system-out>
            <system-err></system-err>
        </testcase>
        <testcase name="a::flaky" classname="shape" time="0.1">
            <flakyFailure type="test failure"/>
        </testcase>
        <testcase name="a::fails" classname="shape" time="0.1">
            <failure type="test failure">a &lt;b&gt;</failure>
            <system-err>SKIPPED: not the reason</system-err>
        </testcase>
        <testcase name="b::stops" classname="shape" time="0.1">
            <error type="execution failure"/>
        </testcase>
        <testcase name="b::a_skipped_row_stays" classname="shape::it" time="0.1">
            <system-out>
test b::a_skipped_row_stays ... ok
{"skipped": ["x"]}
</system-out>
            <system-err>type skipped: built without &quot;Noto &amp; Sans&quot;
one more line
SKIPPED: no links here
SKIPPED: no links here
</system-err>
        </testcase>
        <testcase name="b::passes" classname="shape" time="0.1"/>
    </testsuite>
    <testsuite name="shape-tests::it" tests="1" disabled="0" errors="0" failures="0">
        <testcase name="c::passes" classname="shape-tests::it" time="0.1"/>
    </testsuite>
</testsuites>"#;

    fn early(test: &str, why: &str) -> Early {
        Early { test: test.into(), why: why.into() }
    }

    #[test]
    fn a_report_names_the_tests_that_failed_and_those_that_ended_early() {
        let test = "shape::it b::a_skipped_row_stays";
        let mut report = parse(XML).unwrap();
        let expected = Report {
            ran: 1206,
            passed: [("shape".into(), 4), ("shape-tests".into(), 1)].into(),
            failed: vec!["a::fails".into(), "b::stops".into()],
            early: vec![early(test, "type skipped: built without \"Noto & Sans\""), early(test, "SKIPPED: no links here")],
        };
        assert_eq!(report, expected);
        assert_eq!(report.early_tests(), 1);
        let lines = [
            "1 of the 1206 tests said that they skip something:",
            "  shape::it b::a_skipped_row_stays: type skipped: built without \"Noto & Sans\"",
            "  shape::it b::a_skipped_row_stays: SKIPPED: no links here",
        ];
        assert_eq!(report.early_lines(), lines);
        let other = Report {
            ran: 3,
            passed: [("shape".into(), 1), ("edge".into(), 1)].into(),
            failed: vec!["d::fails".into()],
            early: vec![early("edge e::links", "SKIPPED: no links here")],
        };
        report.add(other);
        assert_eq!(report.passed, [("edge".into(), 1), ("shape".into(), 5), ("shape-tests".into(), 1)].into());
        assert_eq!((report.ran, report.early_tests()), (1209, 2));
        assert_eq!(report.failed, ["a::fails", "b::stops", "d::fails"]);
        assert_eq!(Report { ran: 3, ..Report::default() }.early_lines(), [""; 0]);
        assert!(parse("").unwrap_err().contains("`testsuites`"));
        assert!(parse("<testsuites name=\"x\"></testsuites>").unwrap_err().contains("number of tests"));
    }

    #[test]
    fn a_skip_is_a_word_of_its_own_and_not_a_count() {
        let skips = [
            "SKIPPED: x",
            "skipped",
            "no font installed: skipped",
            "Skipping the rest",
            "  type skipped: x",
            "2 pages: SKIPPED (no suite)",
            "skipped: 600 MiB of data is past the limit for the memory here",
        ];
        assert_eq!(skips.map(says_skip), [true; 7]);
        let others = [
            "test a_skipped_row ... ok",
            "\"skipped\": 3",
            "0 (skipped)",
            "unskipped: x",
            "skippedx",
            "",
            "12 runs passed, 0 failed. Skipped 3 module tests",
            "8 passed, 3 skipped",
            "8 passed, 3 skipped: a, b, c",
        ];
        assert_eq!(others.map(says_skip), [false; 9]);
    }

    #[test]
    fn a_font_of_the_build_may_only_be_missing_where_it_is_not_required() {
        let report = |why: &str| Report { ran: 2, early: vec![early("text a::b", why)], ..Report::default() };
        for why in [
            "skipped: built without the default font",
            "SKIPPED: needs the craft-fonts Japanese faces",
            "SKIPPED: no Arabic font (set CRAFT_FONTS_DIR or install one)",
        ] {
            assert_eq!(report(why).missing_fonts(false), Ok(()), "{why}");
            let error = report(why).missing_fonts(true).unwrap_err();
            assert!(error.ends_with("the build misses a font of these tests: text a::b"), "{why}: {error}");
        }
        assert_eq!(report("SKIPPED: no Thai font installed").missing_fonts(true), Ok(()));
    }

    #[test]
    fn a_missing_report_is_none_and_one_over_the_limit_is_refused() {
        let file = File::new().unwrap();
        assert_eq!(file.read(), Ok(None));
        std::fs::write(file.report(), "<testsuites name=\"x\" tests=\"3\"/>").unwrap();
        assert_eq!(file.read(), Ok(Some(Report { ran: 3, ..Report::default() })));
        std::fs::File::create(file.report()).unwrap().set_len(MAX_REPORT + 1).unwrap();
        assert!(file.read().unwrap_err().ends_with("the report has 268435457 bytes, over the limit of 268435456"));
    }

    #[test]
    fn two_runs_have_reports_of_their_own() {
        let (one, other) = (File::new().unwrap(), File::new().unwrap());
        assert_ne!(one.report(), other.report());
        let settings = std::fs::read_to_string(one.settings()).unwrap();
        let path = settings.lines().find_map(|line| line.strip_prefix("path = ")).unwrap();
        assert_eq!(serde_json::from_str::<PathBuf>(path).unwrap(), one.report());
        let [option, value] = one.args();
        let (tool, path) = value.to_str().unwrap().split_once(':').unwrap();
        assert_eq!((option.to_str(), tool, Path::new(path)), (Some("--tool-config-file"), "vectorcraft-xtask", one.settings().as_path()));
        // A `junit` there would win over the settings of the run.
        let config = include_str!("../../.config/nextest.toml");
        assert!(!config.lines().any(|line| line.trim_start().starts_with("junit") || line.contains(".junit")), "{config}");
    }
}
