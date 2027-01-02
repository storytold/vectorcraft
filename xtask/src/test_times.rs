//! How long tests take: the times that each shard of windows-tests.yml writes for the report of its run
//! (.github/scripts/shard_times.py), and the new tests of a pull request that take long
//! (xtask/src/changed.rs).

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::test_report::{Report, Time};

/// Names the file that gets the time of each test, which windows-tests.yml sets.
const ENV: &str = "GATE_TEST_TIMES";

/// A new test that takes longer is named in the result of the light tests.
pub const LONG: Duration = Duration::from_secs(5);

/// Adds the line `start` to the file that [`ENV`] names, before a run of nextest. A shard can run it more
/// than once, and its times are complete when [`save`] has followed each start.
pub fn start() {
    add("start\n");
}

/// Adds the times of `tests`, the report of the run that [`start`] began, to the file that [`ENV`] names.
pub fn save(tests: &Report) {
    add(&lines(&tests.times));
}

/// Adds `text` to the file that [`ENV`] names. A file that cannot be written gives a warning, and the
/// result of the tests stays as it is.
fn add(text: &str) {
    let Some(file) = std::env::var_os(ENV).filter(|f| !f.is_empty()) else { return };
    let file = Path::new(&file);
    if let Err(e) = append(file, text) {
        eprintln!("warning: {}: {e}; the report of the shards lacks times of this one", file.display());
    }
}

/// A line for each of `times`, which is the milliseconds, a tab and the test, and the line `end`.
fn lines(times: &[Time]) -> String {
    let times = times.iter().map(|time| format!("{}\t{}\n", time.taken.as_millis(), time.test));
    times.chain(["end\n".to_owned()]).collect()
}

fn append(file: &Path, text: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(text.as_bytes())
}

/// A function that a change adds, which is a test when nextest runs one of its name.
#[derive(Debug, PartialEq, Eq)]
pub struct NewFunction {
    pub name: String,
    /// The path of its file in the repository.
    pub file: String,
    /// The packages that own or read the file.
    pub packages: Vec<String>,
}

/// A function in the added or the removed lines of a diff.
struct Found<'a> {
    file: &'a str,
    name: &'a str,
    text: Option<String>,
}

/// The file and the name of each function that `diff`, the output of `git diff` without lines around the
/// changes, adds. Each function that `diff` removes leaves out one of its name: one with the same text in
/// any file, which moved, or else one in the same file, which was edited.
pub fn added_functions(diff: &str) -> Vec<(&str, &str)> {
    let lines: Vec<&str> = diff.lines().collect();
    let (mut old, mut new, mut header) = ("", "", false);
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for (at, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git ") {
            (old, new, header) = ("", "", true);
        } else if line.starts_with("@@ ") {
            header = false;
        } else if header {
            // git writes a tab behind a path with a space.
            old = line.strip_prefix("--- a/").map_or(old, |path| path.trim_end_matches('\t'));
            new = line.strip_prefix("+++ b/").map_or(new, |path| path.trim_end_matches('\t'));
        } else if let Some(name) = line.strip_prefix('+').and_then(function) {
            added.push(Found { file: new, name, text: text(&lines[at..], '+') });
        } else if let Some(name) = line.strip_prefix('-').and_then(function) {
            removed.push(Found { file: old, name, text: text(&lines[at..], '-') });
        }
    }
    let moved = |a: &Found, b: &Found| a.text.is_some() && a.text == b.text;
    let edited = |a: &Found, b: &Found| a.file == b.file;
    let mut leave_out = |same: &dyn Fn(&Found, &Found) -> bool| {
        removed.retain(|gone| {
            let at = added.iter().position(|new| new.name == gone.name && same(new, gone));
            at.map(|at| added.remove(at)).is_none()
        });
    };
    leave_out(&moved);
    leave_out(&edited);
    added.into_iter().map(|function| (function.file, function.name)).collect()
}

/// The text without white space of the function that the first of `lines` declares, up to the brace that
/// closes it; `None` when a line before that does not have the `sign` of the diff.
fn text(lines: &[&str], sign: char) -> Option<String> {
    let mut lines = lines.iter().map_while(|line| line.strip_prefix(sign));
    let first = lines.next()?;
    let indent = &first[..first.len() - first.trim_start().len()];
    let mut text = first[first.find("fn ")?..].to_owned();
    if !first.trim_end().ends_with(['}', ';']) {
        loop {
            let line = lines.next()?;
            text.push_str(line);
            if line.strip_prefix(indent).is_some_and(|line| line.trim_end() == "}") {
                break;
            }
        }
    }
    text.retain(|c| !c.is_whitespace());
    Some(text)
}

/// `name` without the `r#` of a raw identifier.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The name of the function that `line` of Rust source declares.
fn function(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if line.starts_with("//") {
        return None;
    }
    let at = line.find("fn ").filter(|at| line[..*at].is_empty() || line[..*at].ends_with(' '))?;
    let name = plain(&line[at + "fn ".len()..]);
    let end = name.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(name.len());
    (end > 0).then(|| &name[..end])
}

/// The tests of `new` that took longer than [`LONG`] by `times`, the slowest first.
pub fn long_new_tests<'a>(times: &'a [Time], new: &[NewFunction]) -> Vec<&'a Time> {
    let mut long: Vec<&Time> = new.iter().flat_map(|function| tests_of(times, function)).filter(|time| time.taken > LONG).collect();
    long.sort_by(|a, b| b.taken.cmp(&a.taken).then_with(|| a.test.cmp(&b.test)));
    long.dedup();
    long
}

/// The tests in `times` that `function` can be. Of several with its name in its packages, they are those
/// in the target that its path names, or else in the targets that can have its file, and of these the
/// ones whose modules have the most names in common with the path. An integration test can have another
/// name than its folder in `tests`.
fn tests_of<'a>(times: &'a [Time], function: &NewFunction) -> Vec<&'a Time> {
    let path: Vec<&str> = function.file.trim_end_matches(".rs").split('/').collect();
    // From the `src` or `tests` of the package on.
    let inside = path.iter().position(|name| ["src", "tests"].contains(name)).map_or(&[][..], |at| &path[at..]);
    let target = |time: &Time| {
        let (folder, has_file) = match time.target() {
            None => ("src", inside == ["src", "lib"]),
            Some(target) => match target.strip_prefix("bin/") {
                // The program of `src/main.rs` can have any name.
                Some(program) => ("src", inside.starts_with(&["src", "bin", program]) || inside == ["src", "main"]),
                None => ("tests", inside.starts_with(&["tests", target])),
            },
        };
        usize::from(inside.starts_with(&[folder])) + usize::from(has_file)
    };
    let common = |time: &Time| time.name().split("::").filter(|part| path.contains(part)).count();
    let named = |time: &&Time| {
        time.name().rsplit("::").next().map(plain) == Some(function.name.as_str()) && function.packages.iter().any(|p| p == time.package())
    };
    let found: Vec<((usize, usize), &Time)> = times.iter().filter(named).map(|time| ((target(time), common(time)), time)).collect();
    let most = found.iter().map(|(near, _)| *near).max();
    found.into_iter().filter(|(near, _)| Some(*near) == most).map(|(_, time)| time).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// .github/scripts/tests/test_shard_times.py reads the same lines.
    #[test]
    fn each_run_of_a_shard_adds_its_lines() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("times.tsv");
        append(&file, &lines(&[Time::of("shape a::quick", 250), Time::of("shape::it b::slow", 61_500)])).unwrap();
        append(&file, &lines(&[])).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "250\tshape a::quick\n61500\tshape::it b::slow\nend\nend\n");
    }

    #[test]
    fn a_diff_gives_the_functions_it_adds_and_not_those_it_moves() {
        let diff = "\
diff --git a/crates/a/src/old.rs b/crates/a/src/old.rs
deleted file mode 100644
--- a/crates/a/src/old.rs
+++ /dev/null
@@ -1,8 +0,0 @@
-fn moved() {
-    draw();
-}
-fn gone() {
-}
-fn other_text() {
-    draw();
-}
diff --git a/crates/a/src/new name.rs b/crates/a/src/new name.rs
new file mode 100644
--- /dev/null
+++ b/crates/a/src/new name.rs\t
@@ -0,0 +1,16 @@
+    fn moved() {
+        draw();
+    }
+    fn moved() {
+        another();
+    }
+    fn other_text() {
+        read();
+    }
+    #[test] fn in_one_line() {}
+    fn r#type() {}
+    pub async fn waits<T>(x: T) {
+    // fn in_a_comment() {
+    let often = 1;
+    fn
+++ b/not/a/header.rs
+    fn after_it() {
diff --git a/crates/b/src/lib.rs b/crates/b/src/lib.rs
--- a/crates/b/src/lib.rs
+++ b/crates/b/src/lib.rs
@@ -4 +4 @@ fn around() {
-fn edited() {
+fn edited() -> bool {
@@ -9,0 +10 @@ fn around() {
+fn größe() {
";
        let new = "crates/a/src/new name.rs";
        let names = ["moved", "other_text", "in_one_line", "type", "waits", "after_it"];
        let expected: Vec<_> = names.map(|name| (new, name)).into_iter().chain([("crates/b/src/lib.rs", "größe")]).collect();
        assert_eq!(added_functions(diff), expected);
        assert_eq!(added_functions(""), [("", ""); 0]);
    }

    #[test]
    fn a_new_test_is_found_by_its_name_its_package_and_its_file() {
        let new = |name: &str, file: &str| NewFunction { name: name.into(), file: file.into(), packages: vec!["shape".into(), "shape-tests".into()] };
        let times = [
            Time::of("shape cmd::graph::tests::draws", 7200),
            Time::of("shape cmd::effect::tests::draws", 9000),
            Time::of("shape-tests cmd::graph::tests::draws", 8000),
            Time::of("other cmd::graph::tests::draws", 9000),
            Time::of("shape cmd::graph::tests::draws_more", 9000),
            Time::of("shape::it graph::reads", 5001),
            Time::of("shape::it graph::at_the_limit", 5000),
            Time::of("shape tests::r#type", 6000),
        ];
        let long = |new: &[NewFunction]| long_new_tests(&times, new).into_iter().map(|t| t.test.as_str()).collect::<Vec<_>>();
        let draws = || new("draws", "crates/shape/src/cmd/graph/tests.rs");
        let both = ["shape-tests cmd::graph::tests::draws", "shape cmd::graph::tests::draws"];
        assert_eq!(long(&[draws()]), both);
        let limit = new("at_the_limit", "crates/shape/tests/it/graph.rs");
        let reads = new("reads", "crates/shape/tests/it/graph.rs");
        assert_eq!(long(&[reads, draws(), draws(), limit]), [both[0], both[1], "shape::it graph::reads"]);
        assert_eq!(long(&[new("type", "crates/shape/src/lib.rs")]), ["shape tests::r#type"]);
        assert_eq!(long(&[new("no_test", "crates/shape/src/lib.rs")]), [""; 0]);
        assert_eq!(long(&[]), [""; 0]);
    }

    /// The quick one of two tests with a name is the new one, so the slow one is not named for it.
    #[test]
    fn an_old_slow_test_with_the_name_of_a_new_one_is_not_named() {
        for (old, quick, file) in [
            ("shape a::tests::draws", "shape b::tests::draws", "src/b.rs"),
            ("shape::old draws", "shape::new draws", "tests/new.rs"),
            ("shape::old draws", "shape::new draws", "tests/new/main.rs"),
            ("shape draws", "shape::new draws", "tests/new.rs"),
            ("shape::bin/tool a::tests::draws", "shape::shape_it a::draws", "tests/it/a.rs"),
            ("shape::old draws", "shape draws", "src/lib.rs"),
            ("shape::bin/tool tests::draws", "shape tests::draws", "src/lib.rs"),
            ("shape::it a::draws", "shape::bin/tool a::draws", "src/tests/it/a.rs"),
            ("shape a::draws", "shape::it a::draws", "tests/it/src/a.rs"),
            ("shape::old draws", "shape::bin/tool draws", "src/main.rs"),
            ("shape tests::draws", "shape::bin/tool tests::draws", "src/main.rs"),
            ("shape tests::draws", "shape::bin/tool tests::draws", "src/bin/tool.rs"),
            ("shape::bin/other draw::draws", "shape::bin/tool draw::draws", "src/bin/tool/draw.rs"),
        ] {
            let times = [Time::of(old, 9000), Time::of(quick, 10)];
            let new = || NewFunction { name: "draws".into(), file: format!("crates/shape/{file}"), packages: vec!["shape".into()] };
            assert_eq!(long_new_tests(&times, &[new()]), [] as [&Time; 0], "{file}");
            let times = [Time::of(old, 10), Time::of(quick, 9000)];
            assert_eq!(long_new_tests(&times, &[new()]), [&times[1]], "{file}");
        }
    }
}
