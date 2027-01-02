//! The time limit of the light tests (xtask/src/changed.rs). A run that reaches it says how far it
//! came, and has failed only when a test or the build failed before.
//!
//! GNU `timeout` ends the command with SIGTERM. nextest passes the signal to the tests that still run,
//! names them `SIGTERM` and prints its summary, which [`Seen`] keeps.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::changed::{counted, grouped};
use crate::test_report::Report;

/// The limit in minutes, which light-tests.yml sets. Without it there is none, and no `timeout` is
/// needed.
const ENV: &str = "LIGHT_TESTS_MINUTES";

/// The exit status of `timeout` for a command that it ended with SIGTERM.
const ENDED: i32 = 124;

/// When the commands of a run have to end.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub minutes: u64,
    end: Instant,
}

/// Which processes `timeout` sends SIGTERM to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Cargo and the compilers it started.
    Group,
    /// Only the command. nextest kills its tests at once when it gets the signal a second time, and
    /// `timeout` sends one to the command and one to its group.
    Command,
}

impl Limit {
    /// The limit that [`ENV`] sets, from now on.
    pub fn from_env() -> Result<Option<Self>, String> {
        let minutes = parse(std::env::var(ENV).ok().as_deref())?;
        Ok(minutes.map(|minutes| Self::new(minutes, Duration::from_secs(minutes * 60))))
    }

    fn new(minutes: u64, left: Duration) -> Self {
        Self { minutes, end: Instant::now() + left }
    }

    /// `cmd` under `timeout` with the seconds that are left. 0 would be no limit.
    fn command(&self, cmd: &Command, stop: Stop) -> Command {
        within(cmd, self.end.saturating_duration_since(Instant::now()).as_secs().max(1), stop)
    }
}

/// The minutes in `value`; an unset or empty one is no limit.
fn parse(value: Option<&str>) -> Result<Option<u64>, String> {
    let Some(value) = value.filter(|v| !v.is_empty()) else { return Ok(None) };
    match value.parse() {
        Ok(minutes @ 1..=1440) => Ok(Some(minutes)),
        _ => Err(format!("{ENV}: `{value}` is not a number of minutes from 1 to 1440")),
    }
}

/// `cmd` as `timeout` runs it for `seconds`.
fn within(cmd: &Command, seconds: u64, stop: Stop) -> Command {
    let mut c = Command::new("timeout");
    if stop == Stop::Command {
        c.arg("--foreground");
    }
    c.args(["--kill-after=60", &seconds.to_string()]).arg(cmd.get_program()).args(cmd.get_args());
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => c.env(name, value),
            None => c.env_remove(name),
        };
    }
    if let Some(folder) = cmd.get_current_dir() {
        c.current_dir(folder);
    }
    c
}

/// Runs `cmd`, shown as `what`, which must exit successfully. `Some` when it reached `limit`.
pub fn run(cmd: Command, what: &str, limit: Option<Limit>, stop: Stop) -> Result<Option<Seen>, String> {
    let Some(limit) = limit else { return crate::run(cmd, what).map(|()| None) };
    let what = crate::test_seed::shown(&cmd, what);
    eprintln!("$ {what}");
    let failed = |e: std::io::Error| format!("{what}: {e}");
    let mut child = limit.command(&cmd, stop).stderr(Stdio::piped()).spawn().map_err(|e| format!("{what}: failed to spawn `timeout`: {e}"))?;
    let mut seen = Seen::default();
    let copied = child.stderr.take().map_or(Ok(()), |from| copy(BufReader::new(from), &mut std::io::stderr(), &mut seen));
    let status = child.wait().map_err(failed)?;
    copied.map_err(failed)?;
    match status.code() {
        Some(0) => Ok(None),
        Some(ENDED) => Ok(Some(seen)),
        _ => Err(format!("{what}: exited with {status}")),
    }
}

/// Copies the output `from` to `to` as it comes, and notes in `seen` what the result needs.
fn copy(mut from: impl BufRead, to: &mut impl Write, seen: &mut Seen) -> std::io::Result<()> {
    let mut line = Vec::new();
    while from.read_until(b'\n', &mut line)? > 0 {
        to.write_all(&line)?;
        seen.line(&plain(&String::from_utf8_lossy(&line)));
        line.clear();
    }
    Ok(())
}

/// `line` without its colors (`ESC [ … m`) and the end of the line.
pub fn plain(line: &str) -> String {
    let mut parts = line.split("\x1b[");
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        text.push_str(part.split_once('m').map_or(part, |(_, rest)| rest));
    }
    text.trim_end().to_owned()
}

/// What the output of a command that reached the limit says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Cargo or a compiler reported an error before any test ran.
    build_error: bool,
    /// nextest started the tests.
    started: bool,
    /// nextest got the signal of the limit.
    canceled: bool,
    /// The names of the tests that a SIGTERM or SIGKILL ended before that, which is a failure.
    terminated: Vec<String>,
    /// nextest's summary, and the tests it names below it.
    summary: Option<Summary>,
}

/// nextest's summary of a run.
#[derive(Debug, Default, PartialEq, Eq)]
struct Summary {
    passed: usize,
    ran: usize,
    /// How many tests the run has, with those that did not start.
    of: usize,
    /// How many tests ended with the SIGTERM of the limit, or with the SIGKILL that nextest sends a
    /// test that still runs 10 seconds later.
    stopped: usize,
    /// The names of the tests that failed.
    failed: Vec<String>,
}

impl Seen {
    /// Notes a line of the output, without its colors.
    fn line(&mut self, line: &str) {
        let trimmed = line.trim_start();
        if let Some(summary) = trimmed.strip_prefix("Summary [").and_then(summary) {
            self.summary = Some(summary);
        } else if let Some(summary) = &mut self.summary {
            // A test that did not pass is named again below the summary.
            match ended(trimmed) {
                Some(("SIGTERM" | "SIGKILL", name)) if !self.terminated.iter().any(|t| t == name) => summary.stopped += 1,
                Some((how, name)) if !["PASS", "SLOW", "LEAK"].contains(&how) => summary.failed.push(name.to_owned()),
                _ => {}
            }
        } else if trimmed.starts_with("Cancelling due to signal") {
            self.canceled = true;
        } else if let Some(("SIGTERM" | "SIGKILL", name)) = ended(trimmed).filter(|_| !self.canceled) {
            self.terminated.push(name.to_owned());
        } else if trimmed.starts_with("Starting ") {
            self.started = true;
        } else if !self.started && (line.starts_with("error:") || line.starts_with("error[")) {
            self.build_error = true;
        }
    }

    /// The result of a build or a run of the tests `part` that ended after `minutes`: `Ok` when nothing
    /// failed before, and `Err` when something did or the output does not say.
    pub fn result(&self, minutes: u64, part: Part) -> Result<String, String> {
        let time = format!("finished in {minutes} minute{}", if minutes == 1 { "" } else { "s" });
        let of = self.summary.as_ref().map(|s| format!("{} of {}", grouped(s.passed), grouped(s.of)));
        let changed = |before: &Report| counted(before.passed.values().sum(), "changed test");
        let passed = match (part, of) {
            (Part::Others(before), Some(of)) => format!("{} and {of} others passed", changed(before)),
            (Part::Changed, Some(of)) => format!("{of} changed tests passed"),
            (Part::All, Some(of)) => format!("{of} tests passed"),
            (Part::Others(before), None) if !before.failed.is_empty() || !self.build_error && !self.started => format!("{} passed", changed(before)),
            (_, None) if self.build_error => return Err(format!("The build of the tests failed; its log says why; not {time}")),
            (_, None) if self.started => return Err(format!("Not {time}, and the tests gave no result; their log says why")),
            (_, None) => return Ok(format!("Not {time}: the build of the tests takes longer; the full CI tests it")),
        };
        let mut failed: Vec<&str> = Vec::new();
        if let Part::Others(before) = part {
            failed.extend(before.failed.iter().map(String::as_str));
        }
        failed.extend(self.summary.iter().flat_map(|s| &s.failed).map(String::as_str));
        if !failed.is_empty() {
            return Err(format!("{} failed: {}; not {time}: {passed}", grouped(failed.len()), failed.join(", ")));
        }
        if self.summary.as_ref().is_some_and(|s| s.passed + s.stopped != s.ran) {
            return Err(format!("The test run failed; its log says why; not {time}: {passed}"));
        }
        Ok(format!("Not {time}: {passed}, none failed; the full CI tests it"))
    }
}

/// The tests of a run of [`crate::changed`].
#[derive(Debug, Clone, Copy)]
pub enum Part<'a> {
    /// All of them.
    All,
    /// The changed tests, which run before the others.
    Changed,
    /// The others, after the changed tests with this report.
    Others(&'a Report),
}

/// The numbers of nextest's summary, from the text behind `Summary [`:
/// ` 854.416s] 6179/25105 tests run: 6175 passed (9 slow), 4 failed, 28 skipped`.
fn summary(text: &str) -> Option<Summary> {
    let (counts, results) = text.split_once("] ")?.1.split_once(" run: ")?;
    let counts = counts.split(' ').next()?;
    let (ran, of) = counts.split_once('/').unwrap_or((counts, counts));
    let passed = results.split_once(" passed")?.0;
    Some(Summary { passed: passed.parse().ok()?, ran: ran.parse().ok()?, of: of.parse().ok()?, ..Summary::default() })
}

/// How a test ended and its name, from a line such as
/// `SIGTERM [  40.770s] ( 6176/25105) vectorcraft-engine cmd::retype::tests::a_name`.
fn ended(line: &str) -> Option<(&str, &str)> {
    let (how, rest) = line.split_once(" [")?;
    let is_status = how.starts_with(|c: char| c.is_ascii_uppercase()) && !how.contains(|c: char| c.is_ascii_lowercase());
    let rest = rest.split_once("s] ").filter(|(time, _)| is_status && time.trim().parse::<f64>().is_ok())?.1;
    let rest = if rest.starts_with('(') { rest.split_once(") ")?.1 } else { rest };
    rest.split_once(' ').map(|(_, name)| (how, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The end of the light tests of run 52698288134, without the times of the log.
    const STOPPED: &str = "\
\x1b[32;1m    Starting\x1b[0m \x1b[1m19541\x1b[0m tests across \x1b[1m58\x1b[0m binaries (\x1b[1m21\x1b[0m tests \x1b[33;1mskipped\x1b[0m)
\x1b[31;1m  Cancelling\x1b[0m due to \x1b[31;1msignal\x1b[0m: \x1b[1m4\x1b[0m tests still running
\x1b[31;1m     SIGTERM\x1b[0m [   0.043s] ( 3906/19541) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::clipboard::objects::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_contour_gradient_pastes_as_its_fallback\x1b[0m
\x1b[31;1m     Summary\x1b[0m [  68.155s] \x1b[1m3908\x1b[0m/\x1b[1m19541\x1b[0m tests run: \x1b[1m3904\x1b[0m \x1b[32;1mpassed\x1b[0m, \x1b[1m4\x1b[0m \x1b[31;1mfailed\x1b[0m, \x1b[1m21\x1b[0m \x1b[33;1mskipped\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [   0.008s] ( 3905/19541) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::clipboard::objects::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_copied_character_style_has_nothing_of_the_normal_paragraph_style\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [   0.043s] ( 3906/19541) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::clipboard::objects::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_contour_gradient_pastes_as_its_fallback\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [   0.049s] ( 3907/19541) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::clipboard::objects::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_compound_shape_copies_as_its_area\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [   0.094s] ( 3908/19541) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::clipboard::objects::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_cmyk_image_is_copied_in_the_colors_the_canvas_shows\x1b[0m
\x1b[31;1merror\x1b[0m: test run failed
";

    /// The summary of run 52698291579, which also counts slow tests, and the tests below it.
    const STOPPED_SLOW: &str = "\
\x1b[31;1m     Summary\x1b[0m [ 854.416s] \x1b[1m6179\x1b[0m/\x1b[1m25105\x1b[0m tests run: \x1b[1m6175\x1b[0m \x1b[32;1mpassed\x1b[0m (\x1b[1m9\x1b[0m \x1b[33;1mslow\x1b[0m), \x1b[1m4\x1b[0m \x1b[31;1mfailed\x1b[0m, \x1b[1m28\x1b[0m \x1b[33;1mskipped\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [  40.770s] ( 6176/25105) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::retype::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1man_outline_matched_again_stays_matched_when_the_other_ink_takes_the_comparisons\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [  17.146s] ( 6177/25105) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::retype::tests::both_inks\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_similar_font_search_compares_the_letters_in_the_other_ink\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [  36.687s] ( 6178/25105) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::retype::tests::both_inks\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1ma_panel_with_a_drawing_on_it_gives_no_text\x1b[0m
\x1b[31;1m     SIGTERM\x1b[0m [ 342.034s] ( 6179/25105) \x1b[35;1mvectorcraft-engine\x1b[0m \x1b[36mcmd::retype::installed::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1mletters_read_for_other_content_or_params_are_read_again\x1b[0m
";

    /// The line of a test that failed, from a run of the full CI.
    const FAILED: &str = "\x1b[31;1m        FAIL\x1b[0m [   0.011s] (28377/28632) \x1b[35;1mvectorcraft-tools\x1b[0m \x1b[36mxform::freeform::tests\x1b[0m\x1b[36m::\x1b[0m\x1b[34;1man_external_line_removal_clears_the_active_line\x1b[0m";

    /// The last line of a build with an error, from a run of the full CI.
    const NOT_BUILT: &str =
        "\x1b[1m\x1b[91merror\x1b[0m: could not compile `vectorcraft` (bin \"vectorcraft\") due to 8 previous errors; 13 warnings emitted\n";

    /// The result of a command that printed `output` and reached the limit.
    fn result(output: &str) -> Result<String, String> {
        result_of(output, Part::All)
    }

    /// The [`result`] of a run of the tests `part`.
    fn result_of(output: &str, part: Part) -> Result<String, String> {
        let (mut seen, mut copied) = (Seen::default(), Vec::new());
        copy(output.as_bytes(), &mut copied, &mut seen).unwrap();
        assert_eq!(String::from_utf8(copied).unwrap(), output);
        seen.result(50, part)
    }

    #[test]
    fn a_run_that_only_the_limit_ended_has_not_failed() {
        assert_eq!(result(STOPPED).unwrap(), "Not finished in 50 minutes: 3,904 of 19,541 tests passed, none failed; the full CI tests it");
        assert_eq!(result(STOPPED_SLOW).unwrap(), "Not finished in 50 minutes: 6,175 of 25,105 tests passed, none failed; the full CI tests it");
    }

    #[test]
    fn a_test_that_failed_before_the_limit_is_named() {
        let name = "xform::freeform::tests::an_external_line_removal_clears_the_active_line";
        let output = STOPPED.replace("[1m3904", "[1m3903") + FAILED;
        assert_eq!(result(&output).unwrap_err(), format!("1 failed: {name}; not finished in 50 minutes: 3,903 of 19,541 tests passed"));
        // A test that nextest's own limit ended, and one that crashed, failed too.
        for how in ["TIMEOUT", "SIGABRT"] {
            let output = STOPPED.replace("[1m3904", "[1m3903") + &FAILED.replace("FAIL", how);
            assert_eq!(result(&output).unwrap_err(), format!("1 failed: {name}; not finished in 50 minutes: 3,903 of 19,541 tests passed"));
        }
        // A signal ended a test before nextest got the one of the limit; after that it is no failure.
        for signal in ["SIGTERM", "SIGKILL"] {
            let ended = FAILED.replace("FAIL", signal) + "\n";
            let output = STOPPED.replace("[1m3904", "[1m3903");
            let before = output.replacen('\n', &format!("\n{ended}"), 1) + &ended;
            assert_eq!(result(&before).unwrap_err(), format!("1 failed: {name}; not finished in 50 minutes: 3,903 of 19,541 tests passed"));
            let after = "Not finished in 50 minutes: 3,903 of 19,541 tests passed, none failed; the full CI tests it";
            assert_eq!(result(&(output + &ended)).unwrap(), after);
        }
        // A failure that no line names.
        let output = STOPPED.replace("[1m3904", "[1m3903");
        assert_eq!(result(&output).unwrap_err(), "The test run failed; its log says why; not finished in 50 minutes: 3,903 of 19,541 tests passed");
    }

    /// The changed tests run before the others, and their result stays in the one of a run that ends in the
    /// others.
    #[test]
    fn a_run_that_reaches_the_limit_tells_the_changed_tests_from_the_others() {
        let passed = Report { ran: 12, passed: [("shape".into(), 7), ("edge".into(), 5)].into(), ..Report::default() };
        let failed = Report { ran: 2, passed: [("shape".into(), 1)].into(), failed: vec!["a::fails".into()], ..Report::default() };
        let of_changed = "Not finished in 50 minutes: 3,904 of 19,541 changed tests passed, none failed; the full CI tests it";
        assert_eq!(result_of(STOPPED, Part::Changed).unwrap(), of_changed);
        let after = "Not finished in 50 minutes: 12 changed tests and 3,904 of 19,541 others passed, none failed; the full CI tests it";
        assert_eq!(result_of(STOPPED, Part::Others(&passed)).unwrap(), after);
        let both = "1 failed: a::fails; not finished in 50 minutes: 1 changed test and 3,904 of 19,541 others passed";
        assert_eq!(result_of(STOPPED, Part::Others(&failed)).unwrap_err(), both);
        let other = STOPPED.replace("[1m3904", "[1m3903") + FAILED;
        let named = result_of(&other, Part::Others(&failed)).unwrap_err();
        assert!(named.starts_with("2 failed: a::fails, xform::freeform::tests::an_external_line_removal"), "{named}");
        // The limit came before the first of the others.
        let none = "Not finished in 50 minutes: 12 changed tests passed, none failed; the full CI tests it";
        assert_eq!(result_of("", Part::Others(&passed)).unwrap(), none);
        let started = STOPPED.lines().next().unwrap();
        for output in ["", started] {
            let named = result_of(output, Part::Others(&failed)).unwrap_err();
            assert_eq!(named, "1 failed: a::fails; not finished in 50 minutes: 1 changed test passed");
        }
        assert!(result_of(started, Part::Others(&passed)).unwrap_err().contains("the tests gave no result"));
    }

    #[test]
    fn a_build_that_reaches_the_limit_has_failed_only_with_an_error() {
        let building = "\x1b[1m\x1b[92m   Compiling\x1b[0m vectorcraft-doc v0.25.3\n";
        assert_eq!(result(building).unwrap(), "Not finished in 50 minutes: the build of the tests takes longer; the full CI tests it");
        let failed = "The build of the tests failed; its log says why; not finished in 50 minutes";
        assert_eq!(result(&format!("{building}{NOT_BUILT}")).unwrap_err(), failed);
        let coded = "\x1b[1m\x1b[91merror[E0425]\x1b[0m\x1b[1m: cannot find value `x` in this scope\x1b[0m\n";
        assert_eq!(result(&format!("{building}{coded}")).unwrap_err(), failed);
    }

    #[test]
    fn tests_that_give_no_summary_are_a_failure() {
        let started = STOPPED.lines().next().unwrap();
        assert_eq!(result(started).unwrap_err(), "Not finished in 50 minutes, and the tests gave no result; their log says why");
    }

    #[test]
    fn the_command_keeps_its_arguments_environment_and_folder() {
        let mut cmd = Command::new("cargo");
        cmd.args(["nextest", "run"]).env("A", "1").env_remove("B").current_dir("folder");
        let shown = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let limited = within(&cmd, 90, Stop::Command);
        assert_eq!(limited.get_program(), "timeout");
        assert_eq!(shown(&limited), ["--foreground", "--kill-after=60", "90", "cargo", "nextest", "run"]);
        assert_eq!(limited.get_envs().collect::<Vec<_>>(), cmd.get_envs().collect::<Vec<_>>());
        assert_eq!(limited.get_current_dir(), cmd.get_current_dir());
        assert_eq!(shown(&within(&cmd, 90, Stop::Group)), ["--kill-after=60", "90", "cargo", "nextest", "run"]);
    }

    #[test]
    fn the_limit_is_a_number_of_minutes() {
        assert_eq!([None, Some(""), Some("50")].map(parse), [Ok(None), Ok(None), Ok(Some(50))]);
        for value in ["0", "-1", "1441", "5m"] {
            assert_eq!(parse(Some(value)).unwrap_err(), format!("{ENV}: `{value}` is not a number of minutes from 1 to 1440"));
        }
    }

    /// What the command prints after the SIGTERM still counts. The limit of `timeout` is a SIGALRM to
    /// itself, which the command sends once it is ready.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_is_ended_at_the_limit_and_its_last_lines_are_read() {
        let limit = Some(Limit::new(50, Duration::from_secs(3000)));
        let sh = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        let summary = "echo 'Summary [ 1.0s] 2/9 tests run: 2 passed, 0 skipped' >&2";
        let script = format!("trap \"{summary}; exit 100\" TERM; kill -ALRM $PPID; while :; do :; done");
        let ended = run(sh(&script), "waits", limit, Stop::Command).unwrap();
        let expected = Summary { passed: 2, ran: 2, of: 9, ..Summary::default() };
        assert_eq!(ended, Some(Seen { summary: Some(expected), ..Seen::default() }));
        assert_eq!(run(sh("exit 0"), "passes", limit, Stop::Group), Ok(None));
        // A CI run has a seed of its own, which the message shows before the command.
        let shown = crate::test_seed::shown(&sh("exit 100"), "fails");
        assert_eq!(run(sh("exit 100"), "fails", limit, Stop::Group).unwrap_err(), format!("{shown}: exited with exit status: 100"));
    }

    /// The limit comes before those of the step and the job, so the result is still written.
    #[test]
    fn the_workflow_sets_the_limit_below_its_own() {
        let light = include_str!("../../.github/workflows/light-tests.yml").replace("\r\n", "\n");
        let job = crate::gate_groups::job(&light, "tests").unwrap();
        let minutes = |key: &str| -> Vec<u64> { job.iter().filter_map(|l| l.strip_prefix(key)).map(|value| value.trim().parse().unwrap()).collect() };
        let (own, step, job) = (minutes(&format!("      {ENV}:")), minutes("          timeout-minutes:"), minutes("    timeout-minutes:"));
        assert_eq!([own.len(), step.len(), job.len()], [1; 3]);
        // The build of xtask before and the doctests after take a minute each, and the job's setup 4.
        assert!(own[0] + 5 <= step[0] && step[0] + 10 <= job[0], "{own:?} {step:?} {job:?}");
    }
}
