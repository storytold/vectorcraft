//! `cargo xtask test-lint`: tests that a wrong result can pass, in the tests a change touches.
//!
//! Rules, checked in `#[test]` functions (and `#[tokio::test]`, `#[test_case]`,
//! `#[wasm_bindgen_test]`, and `#[test]` inside `proptest!`):
//! * `all-unguarded`: `assert!(….all(…))` in a test that neither checks a length, emptiness,
//!   count, first item or `any` in an assertion's condition or compared operands (a check of a
//!   plain local, such as `xs.len()`, counts for an `.all(…)` only when no code between them may
//!   shrink or replace that local), nor takes an
//!   item by a numeric index (not one it then iterates), or a first item by unwrapping or a
//!   panicking `let … else`: `.all()` is true for an empty
//!   collection (negated `.all(…)`, including `== false`, and predicates saying that no item
//!   matches, with whole negations or `!=` comparisons joined only by `&&`, are left out). An earlier
//!   `assert_eq!`, `debug_assert_eq!` or `prop_assert_eq!` comparing a plain local receiver
//!   (optionally borrowed or viewed through `.as_slice()` or `[..]`) with a non-empty array
//!   literal or `vec![…]` guards only that receiver, and so does an assertion on a local bound to a
//!   count, length or emptiness check. Collections that cannot be empty are also left out:
//!   non-empty array literals; plain locals of the test bound to an array type of a positive length,
//!   to a non-empty array literal or `vec![…]` or a literal range (lengths and repetition counts may
//!   be `const`s of the file) followed only by methods that keep an item (`map`, `iter`, `rev`,
//!   `collect` …), or filled by a `push` or `insert` on every pass of a loop over one, unless later
//!   code may shrink or replace them; and fields the file declares only as arrays of a positive
//!   length. `.windows(k)` and `.chunks_exact(k)` need `k` items. Empty arrays still count. Also
//!   left out: a parenthesized range of literals or constants (`(0..3).all(…)`); a receiver whose
//!   source an earlier equality assertion compares with a non-empty literal (a local bound from the
//!   receiver, or the call the receiver is bound to), when nothing changes the source or a local
//!   the receiver passes as a selector (`r.items(active)`) in between;
//!   and a call to a function of the file that lists every row of a non-empty constant table
//!   without filtering it. A change anywhere in the test counts as a change to the hit;
//! * `only-weak`: every assertion is `is_ok()`, `is_some()`, `!is_empty()` or `len() > 0`, and the
//!   test calls no asserting helper;
//! * `self-compare`: `assert_eq!(x, x)` or `assert_ne!(x, x)` on the same expression, when that
//!   expression calls nothing with arguments (two calls with arguments check determinism) and no
//!   method that returns the next value each time ([`ADVANCING`], such as `next`);
//! * `exit-status-only`: a test that runs a process and checks only its exit status, reading no
//!   output, with a status check in any condition or compared operand of a standard assertion;
//! * `no-assertion`: no assertion macro, `panic!`, `unwrap_err`, `expect_err` or asserting helper,
//!   and no `#[should_panic]`. An asserting helper passed by name as a value
//!   (`keeping_settings(the_body)`) counts, unless a local binding or parameter shadows the name,
//!   and so does an `#[ignore = "…"]` test that prints. A top-level test's call reaches the helper
//!   of its own file when the file defines one of that name at its top level;
//! * `early-return`: a silent bare `return` before the end of the test whose guard tests a value
//!   from the code under test. Left out: a return after an assertion in its block, one whose
//!   statement or line has a comment or a printed note saying why, and guards on files, fonts,
//!   corpora, environment variables, the platform or a child process;
//! * `ignore-without-reason`: `#[ignore]` with no `= "reason"`;
//! * `env-gate-unset`: `env::var("NAME")` in a test where no CI workflow, the shared gate or the
//!   file's code sets `NAME`; workflow mapping keys and `NAME=` assignments count, but comments,
//!   string literals, `echo` or `printf` output that is not written to `$GITHUB_ENV`, and variable
//!   reads do not;
//! * `sleep`: `thread::sleep` in test code, or a bare `sleep(…)` in a file that imports it. Left
//!   out: the pause of a `while` or `loop` that checks a condition (its condition or body calls a
//!   function or method besides reading the clock), also under an `if` or `match` inside that
//!   loop, and the delay inside a closure passed to `spawn` whose thread handle the test drops;
//! * `wall-clock`: an assertion in test code whose condition or compared operands read the clock
//!   (`Instant::now()`, `SystemTime::now()`, `.elapsed()`), or that expects a wait to time out.
//!   The rule skips Tokio's controllable clock and skips `.elapsed()` in files that use Tokio's
//!   `Instant`. It checks `timed_out()` on condition variable waits and error checks such as
//!   `is_err()` or a `Timeout` variant on channel and future waits. It skips Tokio timeouts in
//!   `#[tokio::test(start_paused = true)]` tests. An assertion may read the value directly or
//!   through a local in scope, including a value assigned to it in a branch, loop or closure that
//!   may have run. A reading passed as an argument to a call other than a time
//!   conversion or an `unwrap` is input to the code under test and is left out, as are failure
//!   messages and `duration_since` between two times that read no clock;
//! * `reads-source`: test code that reads Rust source (`include_str!` of a `.rs` file,
//!   `read_to_string` of a path with a `.rs` literal, or a `.ends_with(".rs")` check that selects
//!   files from a listing, is in a function that reads a file or stream, or is in a function that
//!   calls a function defined in the file whose body reads one, regardless of the receiver or
//!   arguments), outside the source audits in [`SOURCE_AUDITS`];
//! * `census`: a test that loops over a whole table (a `SCREAMING_CASE` constant, `Type::ALL`,
//!   `Type::iter()`, or a call named `all`, `catalog`, `registry`, `presets`, `swatches`,
//!   `entries`, `variants`, `commands`, `builtins` or `palette`, or ending or starting with one of
//!   those after `_`) where every assertion in the loop only checks presence (`is_some`, `is_ok`,
//!   `is_empty`, `contains`, `starts_with`, `is_finite`, `len() > 0`) or compares with a lookup or
//!   parse of the entry, or asserts `.all(…)` of such a predicate over a whole table. A loop that
//!   passes the entry to a call together with other state (a command run, a file written, a
//!   render) is a table of behavior cases and is not reported;
//! * `mirror`: `assert_eq!(f(a), f(b) <op> …)`, where the expected side derives its value from a
//!   second call of the same function (same path) with arithmetic, so a fault in `f` moves both
//!   sides; builders and conversions (`new`, `from`, `to_string` …) are left out, as are the same
//!   arithmetic on both sides and two reads that differ only in the entry they name (a string or
//!   integer literal, a local or an indexed element);
//! * `constant-echo`: every assertion of the test compares only constants, literals and enum
//!   variants, without arithmetic or bitwise operators on user values;
//! * `fixture-only`: every assertion reads only constants, literals and immutable locals of the
//!   test bound (in scope) to such values, so nothing the code under test returned is checked;
//!   `into`, and a method such as `to_string` on a value of a type the test names (`Input { n: 5 }`),
//!   run code of that type and do not count as reading a fixture. Arithmetic and bitwise operators
//!   on user values or containers holding them also run code under test;
//! * `never-run`: a test that the `cfg` attributes on it, on the items around it or on the `mod`
//!   declarations above its file leave out of every target CI runs tests on (Linux and FreeBSD on
//!   x86_64, and Windows for the app and the UI crate's print tests). A test that still builds on
//!   macOS or Windows is listed without failing the check: it tests code or behavior of that
//!   platform and runs locally there;
//! * `exact-pixel`: in a file that uses egui, an assertion that a screen rect (an identifier `rect`,
//!   `rect_…` or `…_rect`, whole or through a corner, edge or size) equals numbers written out.
//!
//! Test code is a test file (`tests.rs`, `tests_*.rs`, `*_tests.rs`, a file in a `tests` or
//! `benches` folder, `crates/testkit`), an item under `#[cfg(test)]` or `#[cfg(all(test, …))]`,
//! or a test function.
//!
//! An asserting helper is a function or macro in the crate's test code (or in `crates/testkit`)
//! that asserts, panics or calls one that does (every one of that name, when there are several),
//! or a call whose name starts with `assert`, `check`, `verify`, `ensure` or `expect_`.
//!
//! `// test-lint: allow <rule> <reason>` exempts the line it is on and the line below it; for the
//! rules about a whole test it can be on any line from the line above the test attribute to the
//! `fn` line. An allow without a reason exempts nothing.
//!
//! `cargo xtask test-lint` fails on a hit of any rule in the lines and tests changed since a base,
//! except a `never-run` test that builds on macOS or Windows, which it lists without failing. The
//! base is `--base <rev>` or `TEST_LINT_BASE`; in GitHub Actions the first parent of `HEAD` (a pull request's
//! merge commit is checked out, and a shallow checkout fetches that parent); elsewhere the merge
//! base of `HEAD` and `upstream/main` or `origin/main`. Uncommitted and untracked files count as
//! changed. Hits on unchanged lines are counted but do not fail it. `--all` lists every hit in the
//! workspace by crate and rule, and the hits do not make it fail.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Test files that read Rust source on purpose: they audit the source tree.
pub const SOURCE_AUDITS: &[&str] = &[
    "crates/plugins/tests/grant_sites.rs",
    "crates/ui-egui/src/i18n/tests.rs",
    "crates/ui-egui/src/icons.rs",
    "crates/eps/src/import/tests_generators.rs",
];

/// Variables the shared gate workflow and its setup action set on every leg, besides those named
/// in `.github/workflows/*.yml`.
const SHARED_GATE_ENV: &[&str] =
    &["CRAFT_FONTS_DIR", "CRAFT_FONTS_REQUIRED", "GATE_SHARD", "GATE_SHARDS", "NEXTEST_PARTITION", "NEXTEST_ARCHIVE_FILE"];

/// Variables the runner, the operating system or cargo set.
const SYSTEM_ENV: &[&str] = &[
    "HOME",
    "PATH",
    "USER",
    "USERNAME",
    "LOGNAME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "WINDIR",
    "SYSTEMROOT",
    "CI",
    "LANG",
    "SHELL",
    "PWD",
    "OUT_DIR",
];
const SYSTEM_ENV_PREFIXES: &[&str] = &["CARGO_", "NEXTEST", "RUST", "GITHUB_", "RUNNER_", "XDG_"];

/// Larger source files are refused rather than read.
const MAX_FILE: u64 = 16 << 20;

/// The marker of an exemption comment.
const ALLOW: &str = "test-lint: allow ";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    AllUnguarded,
    OnlyWeak,
    SelfCompare,
    ExitStatusOnly,
    NoAssertion,
    EarlyReturn,
    IgnoreWithoutReason,
    EnvGateUnset,
    Sleep,
    WallClock,
    ReadsSource,
    Census,
    Mirror,
    ConstantEcho,
    FixtureOnly,
    NeverRun,
    ExactPixel,
}

impl Rule {
    pub const ALL: [Rule; 17] = [
        Rule::AllUnguarded,
        Rule::OnlyWeak,
        Rule::SelfCompare,
        Rule::ExitStatusOnly,
        Rule::NoAssertion,
        Rule::EarlyReturn,
        Rule::IgnoreWithoutReason,
        Rule::EnvGateUnset,
        Rule::Sleep,
        Rule::WallClock,
        Rule::ReadsSource,
        Rule::Census,
        Rule::Mirror,
        Rule::ConstantEcho,
        Rule::FixtureOnly,
        Rule::NeverRun,
        Rule::ExactPixel,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Rule::AllUnguarded => "all-unguarded",
            Rule::OnlyWeak => "only-weak",
            Rule::SelfCompare => "self-compare",
            Rule::ExitStatusOnly => "exit-status-only",
            Rule::NoAssertion => "no-assertion",
            Rule::EarlyReturn => "early-return",
            Rule::IgnoreWithoutReason => "ignore-without-reason",
            Rule::EnvGateUnset => "env-gate-unset",
            Rule::Sleep => "sleep",
            Rule::WallClock => "wall-clock",
            Rule::ReadsSource => "reads-source",
            Rule::Census => "census",
            Rule::Mirror => "mirror",
            Rule::ConstantEcho => "constant-echo",
            Rule::FixtureOnly => "fixture-only",
            Rule::NeverRun => "never-run",
            Rule::ExactPixel => "exact-pixel",
        }
    }

    fn advice(self) -> &'static str {
        match self {
            Rule::AllUnguarded => "also assert the expected length (or that the collection is not empty)",
            Rule::OnlyWeak => "assert the value itself (assert_eq! on the result), not only that there is one",
            Rule::SelfCompare => "compare with an expected value written out, or with a second, independent computation",
            Rule::ExitStatusOnly => "also check the output (stdout, stderr or the files written)",
            Rule::NoAssertion => "assert what the code returns or changes",
            Rule::EarlyReturn => "assert the condition instead of returning, so a wrong value fails the test",
            Rule::IgnoreWithoutReason => "write #[ignore = \"why\"]",
            Rule::EnvGateUnset => "set the variable in a CI leg, or make the test run without it",
            Rule::Sleep => "wait on a handshake (channel, barrier) or a controllable clock",
            Rule::WallClock => "assert a count or a cap of the work done, or wait on a handshake or a controllable clock, not on the time it took",
            Rule::ReadsSource => "test the behavior, or add the file to SOURCE_AUDITS in xtask/src/test_lint.rs if it audits the source tree",
            Rule::Census => "test one or a few representative entries and the edge cases (or generate inputs), not every entry of the table",
            Rule::Mirror => "compare with an expected value written out, not with a second call of the same function",
            Rule::ConstantEcho => "assert what the code under test returns, not a constant or literal the test or crate states",
            Rule::FixtureOnly => "assert on what the code under test returns or changes, not on the input the test built",
            Rule::NeverRun => "make the test build on a target CI runs (Linux, FreeBSD), or run it in a CI leg for its target",
            Rule::ExactPixel => {
                "assert relationships (inside its container, not overlapping, order, gap at least a spacing token), not a rect equal to numbers"
            }
        }
    }

    fn from_id(id: &str) -> Option<Rule> {
        Rule::ALL.into_iter().find(|r| r.id() == id)
    }
}

/// A rule broken in a file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub path: String,
    /// 1-based: the line of the finding, or of `fn` for a rule about a whole test.
    pub line: usize,
    pub rule: Rule,
    /// The test it is in; empty for test code outside a test function.
    pub test: String,
    pub note: String,
    /// The first and last line of what the hit covers: the test, from its attribute to its closing
    /// brace, for a rule about a whole test or `all-unguarded`, through the second operand for
    /// `self-compare` and `mirror`, through the compared operand or condition for `exact-pixel`,
    /// through the variable's name for `env-gate-unset`, through the attribute's
    /// `]` for `ignore-without-reason`, through the call's `)` for `reads-source`, else `line`. This span
    /// controls changed-line detection; `all-unguarded` and `self-compare` exemptions still apply
    /// only near `line`.
    pub first: usize,
    pub last: usize,
    /// Lines outside `first..=last` that also count as changes to the hit: the enclosing `cfg`
    /// attributes of a `never-run` test, and the loop or spawn statement around a `sleep`. An
    /// allow comment there does not exempt it.
    pub gates: Vec<usize>,
    /// A `never-run` hit on a test that builds on macOS or Windows, which CI does not test on: it is
    /// listed without failing the check.
    pub report_only: bool,
}

impl Hit {
    /// Whether the hit fails the check when it is on a changed line: every hit does, except a
    /// `never-run` test that builds on macOS or Windows.
    fn fails(&self) -> bool {
        !self.report_only
    }

    fn show(&self) -> String {
        let test = if self.test.is_empty() { String::new() } else { format!(" `{}`", self.test) };
        format!("{}:{}: [{}]{test}: {}", self.path, self.line, self.rule.id(), self.note)
    }
}

/// What the rules need beyond the file: asserting helper names by crate, the variables CI sets, and
/// the `cfg` predicates each file's module inherits from the `mod` declarations above it.
#[derive(Default)]
pub struct Ctx {
    pub helpers: HashMap<String, HashSet<String>>,
    pub ci_env: HashSet<String>,
    pub module_cfgs: HashMap<String, Vec<String>>,
}

/// Whether a parent file's changed lines touch a `mod` declaration or `cfg` attribute that `gates`
/// came from.
fn gate_changed(gates: Option<&Gates>, changed: &BTreeMap<String, Option<BTreeSet<usize>>>) -> bool {
    gates
        .into_iter()
        .flat_map(|g| &g.sources)
        .any(|(parent, lines)| changed.get(parent).is_some_and(|c| c.as_ref().is_none_or(|set| lines.iter().any(|l| set.contains(l)))))
}

/// Whether a change touches the declarations that gate the module file `path` now
/// ([`gate_changed`]), or any file that declared it at the base: an edit there can remove a way for
/// its tests to run, and the base lines may no longer match.
fn route_gate_changed(
    path: &str,
    gates: Option<&Gates>,
    base_gates: Option<&Gates>,
    base_overrides: &Overrides,
    changed: &BTreeMap<String, Option<BTreeSet<usize>>>,
) -> bool {
    gate_changed(gates, changed)
        || base_gates.is_some_and(|g| g.sources.iter().any(|(parent, _)| changed.contains_key(parent)))
        || base_overrides.get(path).is_some_and(|routes| routes.iter().any(|(parent, _)| changed.contains_key(parent)))
}

/// A source file read from the work tree, or `None` when it is missing or larger than [`MAX_FILE`].
fn read_small(root: &Path, path: &str) -> Option<String> {
    let full = root.join(path);
    (std::fs::metadata(&full).ok()?.len() <= MAX_FILE).then(|| std::fs::read_to_string(full).ok()).flatten()
}

/// The scanned files of the tree at `base`, or `None` when Git cannot list it.
fn base_files(root: &Path, base: &str) -> Option<Vec<String>> {
    let list = git(root, &["ls-tree", "-r", "-z", "--name-only", base]).ok()?;
    Some(list.split('\0').filter(|p| !p.is_empty() && is_scanned(p)).map(str::to_owned).collect())
}

/// Cache successful and missing reads for one source tree.
fn cached_read(read: impl Fn(&str) -> Option<String>) -> impl Fn(&str) -> Option<String> {
    let cache = RefCell::new(HashMap::<String, Option<String>>::new());
    move |path| cache.borrow_mut().entry(path.to_owned()).or_insert_with(|| read(path)).clone()
}

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let opts = Options::parse(args)?;
    let read_work = cached_read(|p| read_small(root, p));
    let repo = crate::repo_files(root)?;
    let ci_env = ci_env(root, &repo)?;
    let files: Vec<String> = repo.into_iter().filter(|p| is_scanned(p)).collect();
    if opts.all {
        let sources = read_all(root, &files)?;
        let overrides = with_root_routes(path_overrides(sources.iter().map(|(p, s)| (p.as_str(), s.as_str()))), &files);
        let module_cfgs = module_cfgs(&files, &read_work, &overrides);
        let ctx = Ctx { helpers: asserting_helpers(&sources), ci_env, module_cfgs };
        let hits: Vec<Hit> = sources.iter().flat_map(|(p, s)| lint_file(p, s, &ctx)).collect();
        print!("{}", report(&hits, sources.len()));
        return Ok(());
    }
    let base = resolve_base(root, opts.base)?;
    let changed = changed_lines(root, &base)?;
    let changed: BTreeMap<String, Option<BTreeSet<usize>>> = changed.into_iter().filter(|(p, _)| is_scanned(p)).collect();
    let crates: BTreeSet<String> = changed.keys().map(|p| crate_of(p)).chain([TESTKIT.to_owned()]).collect();
    let helper_files: Vec<String> = files.iter().filter(|p| crates.contains(&crate_of(p))).cloned().collect();
    let present: Vec<String> = changed.keys().filter(|p| root.join(p).is_file()).cloned().collect();
    // Files that load a module through `#[path]`, found with `git grep` (untracked files included)
    // instead of reading the tree, and the target roots beside a shared `tests/<dir>/mod.rs`.
    let overrides = with_root_routes(discover_path_overrides(root, None, &read_work), &files);
    let base_sizes = base_blob_sizes(root, &base);
    let read_base = cached_read(|p| read_base_blob(root, &base, p, MAX_FILE, base_sizes.as_ref()));
    // The base's target roots come from the base tree: a root the change deleted still loaded the
    // shared module beside it.
    let base_overrides =
        with_root_routes(discover_path_overrides(root, Some(&base), &read_base), &base_files(root, &base).unwrap_or_else(|| files.clone()));
    // Files a changed file loads, directly or through other modules: a `cfg` added to their `mod`
    // declaration can turn their tests off without a change to them.
    // Deleted files seed the walk too: a module they loaded at the base may have lost its only CI route.
    let seeds: Vec<String> = changed.keys().cloned().collect();
    let below: Vec<String> =
        descendants(&seeds, &files, &overrides, &base_overrides, &read_work, &read_base).into_iter().filter(|p| !changed.contains_key(p)).collect();
    let gated: Vec<String> = present.iter().chain(&below).cloned().collect();
    let gates = module_gates(&gated, &read_work, &overrides);
    let mut module_cfgs: HashMap<String, Vec<String>> = gates.iter().map(|(p, g)| (p.clone(), g.preds.clone())).collect();
    // A file that a crate target loaded at the base and no longer loads is compiled out: `any()`
    // holds on no target.
    let lost = lost_routes(&gated, &read_work, &overrides, &read_base, &base_overrides);
    for path in lost.keys() {
        module_cfgs.insert(path.clone(), vec!["any()".to_owned()]);
    }
    let ctx = Ctx { helpers: asserting_helpers(&read_all(root, &helper_files)?), ci_env, module_cfgs };
    // The gates the parent declarations gave at the base: a parent edit counts against a child's
    // test when it becomes newly off or moves from report-only to failing.
    let base_gates = module_gates(&gated, &read_base, &base_overrides);
    let base_cfgs = base_gates.iter().map(|(p, g)| (p.clone(), g.preds.clone())).collect();
    let base_ctx = Ctx { helpers: ctx.helpers.clone(), ci_env: ctx.ci_env.clone(), module_cfgs: base_cfgs };
    // The base's `never-run` hits on the file as it was at the base (the current source when the
    // file is new or moved), computed once per file on its first parent-attributed hit.
    let base_off: RefCell<HashMap<String, (String, Vec<Hit>)>> = RefCell::new(HashMap::new());
    let newly_off = |path: &str, src: &str, hit: &Hit| {
        let mut cache = base_off.borrow_mut();
        let (base_src, off) = cache.entry(path.to_owned()).or_insert_with(|| {
            let base_src = read_base(path).unwrap_or_else(|| src.to_owned());
            let off = lint_file(path, &base_src, &base_ctx).into_iter().filter(|h| h.rule == Rule::NeverRun).collect();
            (base_src, off)
        });
        !already_off(off, base_src, src, hit)
    };
    let route_changed = |path: &str| {
        route_gate_changed(path, gates.get(path), base_gates.get(path), &base_overrides, &changed)
            || lost.get(path).is_some_and(|parents| parents.iter().any(|p| changed.contains_key(p)))
    };
    let (mut counted, mut older) = (vec![], 0usize);
    for (path, src) in read_all(root, &present)? {
        let parent_changed = route_changed(&path);
        for hit in lint_file(&path, &src, &ctx) {
            if touches(&hit, changed.get(&path).and_then(Option::as_ref))
                || (hit.rule == Rule::NeverRun && parent_changed && newly_off(&path, &src, &hit))
            {
                counted.push(hit);
            } else {
                older += 1;
            }
        }
    }
    for path in below.iter().filter(|p| route_changed(p)) {
        let Some(src) = read_work(path) else { continue };
        counted.extend(lint_file(path, &src, &ctx).into_iter().filter(|h| h.rule == Rule::NeverRun && newly_off(path, &src, h)));
    }
    finish(&counted, older, present.len(), &base)
}

/// Whether `base`, the hits of `base_src` under the base's gates, has a `never-run` hit for the test
/// of `hit` in `src` that was failing too, unless `hit` is report-only. A test is matched by its name,
/// the inline modules around it and its place among the tests of that name in those modules, so
/// lines that moved still match and tests of one name in different inline modules stay apart, even
/// when a change removes one of the modules.
fn already_off(base: &[Hit], base_src: &str, src: &str, hit: &Hit) -> bool {
    let place = test_place(src, &hit.test, hit.line);
    base.iter().filter(|h| h.rule == Rule::NeverRun && h.test == hit.test && (h.fails() || hit.report_only)).any(|h| match &place {
        Some(place) => test_place(base_src, &h.test, h.line).as_ref() == Some(place),
        None => h.line == hit.line,
    })
}

/// The inline modules around the test `name` whose `fn` is on `line` in `src` (outermost first),
/// and its index among the tests of that name in the same modules.
fn test_place(src: &str, name: &str, line: usize) -> Option<(Vec<String>, usize)> {
    let lines = Lines::new(src);
    let m = mask(src);
    let named: Vec<(Vec<String>, usize)> =
        tests_in(&m).iter().filter(|t| t.name == name).map(|t| (inline_modules(&m, t.fn_at), lines.of(t.fn_at))).collect();
    let (scope, _) = named.iter().find(|(_, l)| *l == line)?;
    let index = named.iter().filter(|(s, _)| s == scope).position(|(_, l)| *l == line)?;
    Some((scope.clone(), index))
}

/// The names of the inline `mod <name> { … }` blocks around `at` in the masked text `m`, outermost
/// first.
fn inline_modules(m: &[u8], at: usize) -> Vec<String> {
    inline_module_blocks(m, at).into_iter().map(|(_, name)| String::from_utf8_lossy(name).into_owned()).collect()
}

fn inline_module_blocks(m: &[u8], at: usize) -> Vec<(usize, &[u8])> {
    let mut open = vec![];
    for (i, &c) in m.iter().enumerate().take(at) {
        match c {
            b'{' => {
                open.push(inline_module_name(&m[..i]).map(|name| (i, name)));
            }
            b'}' => {
                open.pop();
            }
            _ => {}
        }
    }
    open.into_iter().flatten().collect()
}

fn inline_module_name(before_brace: &[u8]) -> Option<&[u8]> {
    let head = before_brace.trim_ascii_end();
    let n = head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let (before, name) = head.split_at(head.len() - n);
    let before = before.trim_ascii_end().strip_suffix(b"mod")?;
    (n > 0 && !before.last().copied().is_some_and(is_ident)).then_some(name)
}

/// Changes of the innermost inline module across the masked file, in source order.
struct ModuleIndex {
    changes: Vec<(usize, Option<usize>)>,
    parents: BTreeMap<usize, (Option<usize>, usize)>,
}

impl ModuleIndex {
    fn new(m: &[u8]) -> Self {
        let mut index = Self { changes: vec![], parents: BTreeMap::new() };
        let mut braces = Vec::new();
        let mut current = None;
        let mut depth = 0;
        for (at, &byte) in m.iter().enumerate() {
            if byte == b'{' {
                let module = inline_module_name(&m[..at]).is_some();
                braces.push(module);
                if module {
                    depth += 1;
                    index.parents.insert(at, (current, depth));
                    current = Some(at);
                    index.changes.push((at + 1, current));
                }
            } else if byte == b'}' && braces.pop() == Some(true) {
                current = current.and_then(|open| index.parents[&open].0);
                depth -= 1;
                index.changes.push((at + 1, current));
            }
        }
        index
    }

    fn at(&self, at: usize) -> Option<usize> {
        let end = self.changes.partition_point(|&(from, _)| from <= at);
        end.checked_sub(1).and_then(|i| self.changes[i].1)
    }
}

/// The directory holding the modules that the file `p` declares by name: its own directory for
/// `mod.rs`, `lib.rs`, `main.rs` and crate roots ([`owns_its_dir`]), and the directory named after
/// it otherwise.
fn module_dir(p: &str) -> String {
    let dir = p.rsplit_once('/').map_or("", |(d, _)| d);
    if owns_its_dir(p) { format!("{dir}/") } else { format!("{}/", p.trim_end_matches(".rs")) }
}

/// The files of `files` that the files `start` load, directly or through modules in between: the
/// files under their module directories and the files their current or base `#[path]` declarations load.
/// A file loaded through `#[path]` also loads the modules it declares by name from its own directory
/// (`mod child;` in `impl/platform.rs` loads `impl/child.rs`), read through `read` and, for the
/// declarations a change removed, through `read_base`.
fn descendants(
    start: &[String],
    files: &[String],
    overrides: &Overrides,
    base_overrides: &Overrides,
    read: &dyn Fn(&str) -> Option<String>,
    read_base: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut seen: BTreeSet<String> = start.iter().cloned().collect();
    let mut frontier: Vec<String> = start.to_vec();
    let mut out = vec![];
    while !frontier.is_empty() {
        let beside = |p: &String| -> Vec<String> {
            if owns_its_dir(p) || !(overrides.contains_key(p) || base_overrides.contains_key(p)) {
                return vec![];
            }
            let dir = p.rsplit_once('/').map_or("", |(d, _)| d);
            [read(p), read_base(p)]
                .into_iter()
                .flatten()
                .flat_map(|src| declared_names(&src))
                .flat_map(|n| [format!("{dir}/{n}.rs"), format!("{dir}/{n}/")])
                .collect()
        };
        let dirs: Vec<String> = frontier.iter().map(|p| module_dir(p)).chain(frontier.iter().flat_map(beside)).collect();
        let next: Vec<String> = files
            .iter()
            .filter(|p| !seen.contains(*p))
            .filter(|p| {
                dirs.iter().any(|d| p.starts_with(d.as_str()))
                    || overrides.get(*p).into_iter().chain(base_overrides.get(*p)).flatten().any(|(parent, _)| frontier.contains(parent))
            })
            .cloned()
            .collect();
        seen.extend(next.iter().cloned());
        out.extend(next.iter().cloned());
        frontier = next;
    }
    out
}

/// The names of the modules `src` declares, by file (`mod child;`) or inline (`mod platform { … }`).
fn declared_names(src: &str) -> Vec<String> {
    let m = mask(src);
    words(&m, b"mod", 0, m.len())
        .into_iter()
        .filter_map(|at| {
            let start = skip_ws(&m, at + 3);
            let end = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
            (end > start && matches!(m.get(skip_ws(&m, end)), Some(b';' | b'{'))).then(|| String::from_utf8_lossy(&m[start..end]).into_owned())
        })
        .collect()
}

/// The command line: `--all`, `--base <rev>`.
#[derive(Debug, Default, PartialEq)]
struct Options {
    all: bool,
    base: Option<String>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Options, String> {
        let mut opts = Options::default();
        let mut it = args.iter();
        while let Some(&arg) = it.next() {
            match arg {
                "--all" if !opts.all => opts.all = true,
                "--base" if opts.base.is_none() => match it.next() {
                    Some(rev) if !rev.is_empty() && !rev.starts_with('-') => opts.base = Some((*rev).to_owned()),
                    _ => return Err("test-lint: --base takes a revision".into()),
                },
                _ => return Err(format!("test-lint: unexpected argument `{arg}` (usage: cargo xtask test-lint [--all] [--base <rev>])")),
            }
        }
        if opts.all && opts.base.is_some() {
            return Err("test-lint: --all checks every file and takes no --base".into());
        }
        Ok(opts)
    }
}

fn finish(counted: &[Hit], older: usize, files: usize, base: &str) -> Result<(), String> {
    let older = if older == 0 { String::new() } else { format!("; {older} hit(s) on unchanged lines of those files are not counted") };
    let (failing, reported): (Vec<&Hit>, Vec<&Hit>) = counted.iter().partition(|h| h.fails());
    if !reported.is_empty() {
        println!(
            "test-lint: {} hit(s) on tests that build only on macOS or Windows in the lines changed since {base} (run them there; they do not fail the check):\n  {}",
            reported.len(),
            listing(&reported).join("\n  ")
        );
    }
    if failing.is_empty() {
        println!("test-lint: no failing hits in the changed lines of {files} Rust file(s) since {base}{older}");
        return Ok(());
    }
    Err(format!(
        "{} test-lint hit(s) in the lines changed since {base}{older} (exempt a line with `// {ALLOW}<rule> <reason>`):\n  {}",
        failing.len(),
        listing(&failing).join("\n  ")
    ))
}

/// Each hit, then the advice for each rule they break.
fn listing(hits: &[&Hit]) -> Vec<String> {
    let mut out: Vec<String> = hits.iter().map(|h| h.show()).collect();
    let rules: BTreeSet<Rule> = hits.iter().map(|h| h.rule).collect();
    out.extend(rules.iter().map(|r| format!("{}: {}", r.id(), r.advice())));
    out
}

/// `--all`: counts by crate and rule, then every hit.
fn report(hits: &[Hit], files: usize) -> String {
    let mut by_crate: BTreeMap<String, BTreeMap<Rule, usize>> = BTreeMap::new();
    for h in hits {
        *by_crate.entry(crate_of(&h.path)).or_default().entry(h.rule).or_default() += 1;
    }
    let mut out = format!("test-lint --all: {} hit(s) in {files} Rust file(s)\n\nby rule:\n", hits.len());
    for rule in Rule::ALL {
        out += &format!("  {:<22} {}\n", rule.id(), hits.iter().filter(|h| h.rule == rule).count());
    }
    out += "\nby crate:\n";
    for (krate, rules) in &by_crate {
        let list: Vec<String> = rules.iter().map(|(r, n)| format!("{} {n}", r.id())).collect();
        out += &format!("  {krate}: {}\n", list.join(", "));
    }
    out += "\nhits:\n";
    for h in hits {
        out += &format!("  {}\n", h.show());
    }
    out
}

/// Rust files the lint reads.
fn is_scanned(path: &str) -> bool {
    path.ends_with(".rs") && ["crates/", "apps/", "xtask/"].iter().any(|d| path.starts_with(d))
}

/// `crates/<name>` or `apps/<name>` for a file in one, else its first path component.
fn crate_of(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [top @ ("crates" | "apps"), name, _, ..] => format!("{top}/{name}"),
        [first, ..] => (*first).to_owned(),
        [] => String::new(),
    }
}

fn read_all(root: &Path, paths: &[String]) -> Result<Vec<(String, String)>, String> {
    paths
        .iter()
        .map(|p| {
            let full = root.join(p);
            let len = std::fs::metadata(&full).map_err(|e| format!("{p}: {e}"))?.len();
            if len > MAX_FILE {
                return Err(format!("{p}: {len} bytes, over test-lint's limit of {MAX_FILE}"));
            }
            Ok((p.clone(), std::fs::read_to_string(&full).map_err(|e| format!("{p}: {e}"))?))
        })
        .collect()
}

// ---- Git: the base and the changed lines ----

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").current_dir(root).args(args).output().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The file `path` as it is at `rev`, or `None` when it is missing there or its blob is larger
/// than `limit` bytes. `size` and `show` take the `rev:path` object name and give the blob's
/// size and text; a blob over the limit is never passed to `show`.
fn read_blob(rev: &str, path: &str, limit: u64, size: impl Fn(&str) -> Option<u64>, show: impl Fn(&str) -> Option<String>) -> Option<String> {
    let spec = format!("{rev}:{path}");
    if size(&spec)? > limit {
        return None;
    }
    show(&spec)
}

/// [`read_blob`] through Git in `root`.
fn read_git_blob(root: &Path, rev: &str, path: &str, limit: u64) -> Option<String> {
    let size = |spec: &str| git(root, &["cat-file", "-s", spec]).ok()?.parse().ok();
    read_blob(rev, path, limit, size, |spec| git(root, &["show", spec]).ok())
}

/// Reads a base blob without trimming whitespace, so source line numbers stay intact.
fn read_git_blob_verbatim(root: &Path, rev: &str, path: &str, limit: u64) -> Option<String> {
    let size = |spec: &str| git(root, &["cat-file", "-s", spec]).ok()?.parse().ok();
    read_blob(rev, path, limit, size, |spec| {
        let out = Command::new("git").current_dir(root).args(["cat-file", "blob", spec]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    })
}

fn read_base_blob(root: &Path, rev: &str, path: &str, limit: u64, sizes: Option<&HashMap<String, u64>>) -> Option<String> {
    match sizes.and_then(|sizes| sizes.get(path)).copied() {
        Some(size) => read_blob(rev, path, limit, |_| Some(size), |spec| git(root, &["show", spec]).ok()),
        None => read_git_blob(root, rev, path, limit),
    }
}

/// The size of each `.rs` blob in the tree at `rev`, or `None` when either Git command fails.
fn base_blob_sizes(root: &Path, rev: &str) -> Option<HashMap<String, u64>> {
    let list = git(root, &["ls-tree", "-r", "-z", "--name-only", rev, "--", "crates", "apps", "xtask"]).ok()?;
    // Each batch request is one line; paths with newlines use read_git_blob instead.
    let paths: Vec<&str> = list.split('\0').filter(|path| is_scanned(path) && !path.contains('\n')).collect();
    let input: String = paths.iter().map(|path| format!("{rev}:{path}\n")).collect();
    let mut child = Command::new("git")
        .current_dir(root)
        .arg("cat-file")
        .arg("--batch-check=%(objectsize)")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let output = std::thread::scope(|scope| {
        let writer = match std::thread::Builder::new().spawn_scoped(scope, move || stdin.write_all(input.as_bytes())) {
            Ok(writer) => writer,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        };
        let output = child.wait_with_output().ok();
        writer.join().ok()?.ok()?;
        output
    })?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let mut lines = output.lines();
    let mut sizes = HashMap::new();
    for path in paths {
        let size = lines.next()?;
        if !size.ends_with("missing") {
            sizes.insert(path.to_owned(), size.parse().ok()?);
        }
    }
    Some(sizes)
}

fn resolve_base(root: &Path, explicit: Option<String>) -> Result<String, String> {
    if let Some(rev) = explicit.or_else(|| std::env::var("TEST_LINT_BASE").ok().filter(|v| !v.is_empty())) {
        return git(root, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
            .map_err(|_| format!("test-lint: base `{rev}` is not a commit"));
    }
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        if let Ok(parent) = git(root, &["rev-parse", "--verify", "--quiet", "HEAD^1^{commit}"]) {
            return Ok(parent);
        }
        let head = git(root, &["rev-parse", "HEAD"])?;
        git(root, &["fetch", "--no-tags", "--quiet", "--depth=2", "origin", &head])?;
        return git(root, &["rev-parse", "--verify", "--quiet", "HEAD^1^{commit}"])
            .map_err(|_| "test-lint: HEAD has no parent to compare with (set TEST_LINT_BASE)".into());
    }
    for main in ["upstream/main", "origin/main"] {
        if let Ok(base) = git(root, &["merge-base", "HEAD", main]) {
            return Ok(base);
        }
    }
    Err("test-lint: no upstream/main or origin/main to compare with; pass --base <rev> or set TEST_LINT_BASE".into())
}

/// The changed files since `base` with their changed lines (new numbering); `None` for a file that
/// is new or untracked. A pure deletion marks the lines before and after it, or line 1 at the top
/// of the file.
fn changed_lines(root: &Path, base: &str) -> Result<BTreeMap<String, Option<BTreeSet<usize>>>, String> {
    let diff = git(
        root,
        &[
            "-c",
            "core.quotepath=off",
            "diff",
            "-U0",
            "--inter-hunk-context=0",
            "--no-color",
            "--no-ext-diff",
            // A Rust file that git takes for binary (a NUL byte, or a `-diff` attribute) still gets
            // a patch with its changed lines.
            "--text",
            // A rename shows as a deletion and an addition, so both paths count as changed.
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            "--",
            "*.rs",
        ],
    )?;
    // A base line inside a literal or a test can affect a finding even when it looks inert.
    // A file that cannot be read counts as all such lines.
    let test_lines: RefCell<HashMap<String, Option<BTreeSet<usize>>>> = RefCell::default();
    let can_change_test = |path: &str, line: usize| {
        let mut cache = test_lines.borrow_mut();
        let lines =
            cache.entry(path.to_owned()).or_insert_with(|| read_git_blob_verbatim(root, base, path, MAX_FILE).map(|src| lines_affecting_tests(&src)));
        lines.as_ref().is_none_or(|l| l.contains(&line))
    };
    // The work tree is the new side of the diff. A file that cannot be read adds no blank lines.
    let new_files: RefCell<HashMap<String, Option<String>>> = RefCell::default();
    let code_after = |path: &str, line: usize| {
        let mut cache = new_files.borrow_mut();
        let src = cache.entry(path.to_owned()).or_insert_with(|| read_small(root, path));
        src.as_deref().map_or(line, |s| next_code_line(s, line))
    };
    let mut out = parse_diff_in(&diff, &can_change_test, &code_after);
    for path in git(root, &["ls-files", "-z", "--others", "--exclude-standard", "--", "*.rs"])?.split('\0').filter(|p| !p.is_empty()) {
        out.insert(path.to_owned(), None);
    }
    Ok(out)
}

/// [`parse_diff_in`] for a diff whose new side has no blank line after a deletion.
#[cfg(test)]
fn parse_diff(diff: &str, can_change_test: &dyn Fn(&str, usize) -> bool) -> BTreeMap<String, Option<BTreeSet<usize>>> {
    parse_diff_in(diff, can_change_test, &|_, line| line)
}

/// The first line of `src`, from 1-based `line` on, that holds code outside comments, or `line`
/// when none does. A line with only a block comment (`/* spacer */`) holds no code.
fn next_code_line(src: &str, line: usize) -> usize {
    let code = mask_parts(src, true, false);
    code.split(|&c| c == b'\n').enumerate().skip(line.saturating_sub(1)).find(|(_, l)| !l.trim_ascii().is_empty()).map_or(line, |(n, _)| n + 1)
}

/// The changed new-side lines in each file. A pure deletion includes its anchor and the following
/// line, or just line 1 when the anchor is 0, unless it deletes only blank lines and line comments
/// ([`inert_deleted_line`]) that `can_change_test(path, old line)` places outside literals and tests.
/// When a hunk removes only blank lines and line comments and one of them can change a test, the
/// changed lines also run from the line after the hunk's new lines up to `code_after(path, line)`,
/// the next new-side line with code, so a `return` that a removed skip comment explained counts
/// as changed.
fn parse_diff_in(
    diff: &str,
    can_change_test: &dyn Fn(&str, usize) -> bool,
    code_after: &dyn Fn(&str, usize) -> usize,
) -> BTreeMap<String, Option<BTreeSet<usize>>> {
    let mut out: BTreeMap<String, Option<BTreeSet<usize>>> = BTreeMap::new();
    let mut current: Option<String> = None;
    // Inside a file's header (from `diff --git` to its first hunk), where `+++ ` names the file.
    let (mut header, mut new_file) = (false, false);
    let mut old: Option<String> = None;
    // The hunk whose removed lines are being read: its new-side start and line count, whether a
    // removed line so far can change code, whether every removed line so far is blank or a line
    // comment, and the old line number of the next removed line.
    type Removed = Option<(usize, usize, bool, bool, usize)>;
    let mut deletion: Removed = None;
    let flush = |deletion: &mut Removed, current: &Option<String>, out: &mut BTreeMap<String, Option<BTreeSet<usize>>>| {
        if let (Some((start, count, true, inert, _)), Some(path)) = (deletion.take(), current.as_ref()) {
            // Only removed comments reach past the next line, to the code that they explained.
            let next = if count == 0 { start.saturating_add(1) } else { start.saturating_add(count) };
            let end = if inert { next.max(code_after(path, next)) } else { next };
            if let Some(Some(lines)) = out.get_mut(path) {
                if count == 0 {
                    lines.extend(start.max(1)..=end);
                } else if inert {
                    lines.extend(next..=end);
                }
            }
        }
    };
    for line in diff.lines() {
        if let (Some((_, _, significant, inert, old_line)), false, Some(path)) = (deletion.as_mut(), header, current.as_deref()) {
            if let Some(deleted) = line.strip_prefix('-') {
                let blank_or_comment = inert_deleted_line(deleted);
                *inert &= blank_or_comment;
                *significant |= !blank_or_comment || can_change_test(path, *old_line);
                *old_line += 1;
                continue;
            }
            if line.starts_with('\\') {
                continue;
            }
        }
        flush(&mut deletion, &current, &mut out);
        if line.starts_with("diff --git ") {
            (header, new_file, old) = (true, false, None);
        } else if header && line.starts_with("new file mode") {
            new_file = true;
        } else if let Some(path) = line.strip_prefix("--- ").filter(|_| header) {
            old = patch_path(path).and_then(|p| p.strip_prefix("a/").map(str::to_owned));
        } else if let Some(path) = line.strip_prefix("+++ ").filter(|_| header) {
            current = patch_path(path).and_then(|p| p.strip_prefix("b/").map(str::to_owned));
            if let Some(p) = &current {
                out.insert(p.clone(), if new_file { None } else { Some(BTreeSet::new()) });
            } else if let Some(p) = old.take().filter(|_| path == "/dev/null") {
                // A deleted file is kept, wholly changed: it may have been a route that loaded a module.
                out.insert(p, None);
            }
        } else if let (Some(hunk), Some(path)) = (line.strip_prefix("@@ "), &current) {
            header = false;
            if let (Some((start, count)), Some(Some(lines))) = (hunk_range(hunk), out.get_mut(path)) {
                if count > 0 {
                    lines.extend(start..start + count);
                }
                deletion = Some((start, count, false, true, hunk_old_start(hunk).unwrap_or(0)));
            }
        }
    }
    flush(&mut deletion, &current, &mut out);
    out
}

/// The first old line of a hunk header's `-a,b +c,d @@`.
fn hunk_old_start(hunk: &str) -> Option<usize> {
    let old = hunk.split_whitespace().find(|w| w.starts_with('-'))?.trim_start_matches('-');
    old.split(',').next()?.parse().ok()
}

/// Base lines where deleting a blank line or comment can change a test finding.
fn lines_affecting_tests(src: &str) -> BTreeSet<usize> {
    let mut out = lines_in_literals(src);
    let lines = Lines::new(src);
    for test in tests_in(&mask(src)) {
        out.extend(lines.of(test.attr)..=lines.of(test.close));
    }
    out
}

/// The 1-based lines of `src` that start inside a string or character literal, where a blank line
/// or a `//` line is part of the literal's value.
fn lines_in_literals(src: &str) -> BTreeSet<usize> {
    // A marker byte at the start of each line stays in the masked text outside literals and is
    // blanked inside one.
    let marked: String = src.split('\n').map(|l| format!("\u{1}{l}")).collect::<Vec<_>>().join("\n");
    let m = mask_parts(&marked, false, true);
    let mut out = BTreeSet::new();
    let mut at = 0;
    for (n, l) in marked.split('\n').enumerate() {
        if m.get(at) == Some(&b' ') {
            out.insert(n + 1);
        }
        at += l.len() + 1;
    }
    out
}

/// Whether a deleted line outside tests and literals can be ignored: a blank line, or a line
/// comment that is not a `test-lint: allow` marker and does not open or close a block comment.
fn inert_deleted_line(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || (t.starts_with("//") && !t.contains(ALLOW.trim_end()) && !t.contains("/*") && !t.contains("*/"))
}

/// The path in a `+++ ` label: git ends a label that contains a space with a tab, and writes a
/// path with a quote, a backslash or a control character as a C-style quoted string.
fn patch_path(label: &str) -> Option<String> {
    let label = label.strip_suffix('\t').unwrap_or(label);
    let Some(quoted) = label.strip_prefix('"') else { return Some(label.to_owned()) };
    let body = quoted.strip_suffix('"')?.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(body.len()), 0);
    while i < body.len() {
        if body[i] != b'\\' {
            out.push(body[i]);
            i += 1;
            continue;
        }
        let c = *body.get(i + 1)?;
        let octal = body.get(i + 1..i + 4).filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c)));
        if let Some(digits) = octal {
            out.push(digits.iter().fold(0u8, |n, d| n.wrapping_mul(8).wrapping_add(d - b'0')));
            i += 4;
            continue;
        }
        out.push(match c {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            other => other,
        });
        i += 2;
    }
    String::from_utf8(out).ok()
}

/// `(start, count)` of the new side of a hunk header's `-a,b +c,d @@`. A pure deletion has count 0
/// and sits between lines c and c + 1; c = 0 places it before line 1.
fn hunk_range(hunk: &str) -> Option<(usize, usize)> {
    let new = hunk.split_whitespace().find(|w| w.starts_with('+'))?.trim_start_matches('+');
    match new.split_once(',') {
        Some((s, c)) => Some((s.parse().ok()?, c.parse().ok()?)),
        None => Some((new.parse().ok()?, 1)),
    }
}

/// Whether `hit` covers a changed line (`None`: the whole file is new).
fn touches(hit: &Hit, changed: Option<&BTreeSet<usize>>) -> bool {
    changed.is_none_or(|lines| lines.range(hit.first..=hit.last).next().is_some() || hit.gates.iter().any(|l| lines.contains(l)))
}

// ---- What CI sets ----

fn ci_env(root: &Path, files: &[String]) -> Result<HashSet<String>, String> {
    let mut names: HashSet<String> = SHARED_GATE_ENV.iter().map(|s| (*s).to_owned()).collect();
    for path in files.iter().filter(|p| p.starts_with(".github/workflows/") && (p.ends_with(".yml") || p.ends_with(".yaml"))) {
        let text = std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"))?;
        names.extend(upper_words(&text));
    }
    Ok(names)
}

/// Workflow mapping keys and assignments with capitalized environment variable names. A `run: |`
/// or `run: >` block is read as one script, so a `{ … }` group that spans lines keeps its
/// redirection. The block ends at the first line indented no deeper than the `run` key, and a
/// folded block joins its lines as YAML does ([`fold_block`]).
fn upper_words(text: &str) -> impl Iterator<Item = String> + '_ {
    let mut units: Vec<(String, bool)> = vec![];
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let code = workflow_code(line);
        let start = code.trim_start().strip_prefix("- ").unwrap_or(code.trim_start()).trim_start();
        // `start` is a suffix of `code`, which is a prefix of `line`, so this is the key's column.
        let key = code.len() - start.len();
        let block = start.strip_prefix("run:").filter(|rest| rest.starts_with(char::is_whitespace)).and_then(|rest| {
            let rest = rest.trim();
            let folded = rest.starts_with('>');
            let marks = rest.strip_prefix(['|', '>'])?;
            // An indentation indicator gives the content's indentation past the `run` key's column.
            let indent = marks.bytes().find(u8::is_ascii_digit).map(|d| key + usize::from(d - b'0'));
            marks.bytes().all(|c| matches!(c, b'-' | b'+') || c.is_ascii_digit()).then_some((folded, indent))
        });
        let Some((folded, indent)) = block else {
            units.push((line.to_owned(), false));
            continue;
        };
        let mut body: Vec<&str> = vec![];
        while let Some(&next) = lines.peek().filter(|l| l.trim().is_empty() || l.len() - l.trim_start().len() > key) {
            body.push(next);
            lines.next();
        }
        let script = if folded { fold_block(&body, indent) } else { body.iter().map(|l| format!("{}\n", l.trim_start())).collect() };
        units.push((script, true));
    }
    units.into_iter().flat_map(|(unit, script)| {
        let (mapping, shell) = if script {
            (None, unit)
        } else {
            let line = workflow_code(&unit);
            let start = line.trim_start().strip_prefix("- ").unwrap_or(line.trim_start()).trim_start();
            let mapping = start
                .split_once(':')
                .filter(|(name, rest)| env_assignment_name(name) && (rest.is_empty() || rest.starts_with(char::is_whitespace)))
                .map(|(name, _)| name.to_owned());
            // The script of a `run:` line, or the line without its list marker, so the first shell
            // word is the command's own.
            let plain = start.strip_prefix("run:").filter(|rest| rest.starts_with(char::is_whitespace)).unwrap_or(start);
            (mapping, workflow_scalar(start).unwrap_or_else(|| plain.to_owned()))
        };
        let code = shell_code(&shell);
        let line = code.as_str();
        let assignments = line.match_indices('=').filter_map(|(at, _)| {
            let name = line[..at].rsplit(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).next().unwrap_or_default();
            let from = at - name.len();
            // A command separator or a subshell opener ends the word before it (`true&&NAME=x`).
            let word_start =
                |p: usize| p == 0 || line.as_bytes().get(p - 1).is_some_and(|c| c.is_ascii_whitespace() || matches!(c, b';' | b'&' | b'|' | b'('));
            // Inside quotes, only a quote that opens a whole word right before the name starts
            // an assignment, not one inside a value (`m="NAME=x"`).
            // A word is an assignment where the shell reads it as one: before the command name
            // (`NAME=x cargo test`), or for a command that reads it as one (`export`, `env`) or
            // that writes it to `$GITHUB_ENV`, not for one that searches for it (`grep`).
            let boundary = match open_quote(line, from) {
                None => word_start(from) && (command_name(line, from).is_none() || assigned_by_command(line, from)),
                // A quoted word is an assignment only for a command that sets variables or in a
                // pipeline that writes `$GITHUB_ENV`, not as an argument (`cargo test -- "N=x"`).
                Some(q) => q + 1 == from && word_start(q) && assigned_by_command(line, q),
            };
            (boundary && env_assignment_name(name) && !line[at + 1..].starts_with(['=', '>']) && !printed(line, from)).then(|| name.to_owned())
        });
        mapping.into_iter().chain(assignments).collect::<Vec<_>>()
    })
}

/// The text of a folded (`>`) YAML block scalar from its content lines. A line break between two
/// lines at the block's indentation becomes a space, a line break before blank lines is dropped and
/// each blank line becomes a line break, and lines indented deeper keep their line breaks and their
/// extra indentation (YAML 1.2.2, section 8.1.3). The block's indentation is `explicit`, from an
/// indentation indicator, or else that of its first line that is not blank.
fn fold_block(body: &[&str], explicit: Option<usize>) -> String {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let base = explicit.unwrap_or_else(|| body.iter().find(|l| !l.trim().is_empty()).map_or(0, |l| indent(l)));
    let (mut out, mut prev, mut blanks) = (String::new(), None::<bool>, 0usize);
    for line in body {
        if line.trim().is_empty() {
            blanks += 1;
            continue;
        }
        let deeper = indent(line) > base;
        let breaks = match prev {
            None => blanks,
            Some(was_deeper) if was_deeper || deeper => blanks + 1,
            Some(_) => blanks,
        };
        if breaks == 0 && prev.is_some() {
            out.push(' ');
        }
        out.extend(std::iter::repeat_n('\n', breaks));
        out.push_str(if deeper { &line[base..] } else { line.trim_start() });
        (prev, blanks) = (Some(deeper), 0);
    }
    out.push('\n');
    out
}

/// The shell words of `text`, split at whitespace outside quotes. A backslash before a line break
/// continues the line.
fn shell_words(text: &str) -> Vec<&str> {
    let (mut out, mut quote, mut escaped, mut start) = (vec![], None, false, None);
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            if c == '\n'
                && let Some(s) = start.take().filter(|&s| s + 1 < i)
            {
                out.push(&text[s..i - 1]);
            }
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escaped = true;
            start.get_or_insert(i);
            continue;
        }
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
            continue;
        }
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push(&text[s..i]);
            }
            continue;
        }
        if matches!(c, '\'' | '"') {
            quote = Some(c);
        }
        start.get_or_insert(i);
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    out
}

/// Whether a shell word assigns a variable (`name=value`).
fn shell_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

/// The command name of the shell command that holds offset `at`, when it starts before `at`:
/// the first word that is not an assignment, a group opener or a keyword such as `then`.
fn command_name(line: &str, at: usize) -> Option<&str> {
    let (start, _) = shell_command(line, at);
    command_word(&line[start..at])
}

/// The first word of `text` that names a command.
fn command_word(text: &str) -> Option<&str> {
    const PREFIXES: &[&str] = &["{", "(", "!", "then", "do", "else", "elif", "if", "while", "until", "time", "command", "builtin", "exec"];
    shell_words(text).into_iter().find(|w| !PREFIXES.contains(w) && !shell_assignment(w))
}

/// Whether a shell command writes to the environment file: a redirection to `$GITHUB_ENV`, or a
/// pipeline command that takes it as its output file (`tee`, `Out-File`, `Add-Content`,
/// `Set-Content`). An `echo` that only names the path prints it. A later redirection of standard
/// output in the same pipeline command (`>> "$GITHUB_ENV" > setup.log`) replaces the first one.
fn writes_env_file(command: &str) -> bool {
    command.match_indices("GITHUB_ENV").any(|(at, name)| {
        let before = command[..at].trim_end_matches(['"', '\'', '$', '{']);
        let before = before.strip_suffix("env:").unwrap_or(before).trim_end_matches(['"', '\'', '$', '{']).trim_end();
        // `>|` redirects like `>`; a quoted `">$GITHUB_ENV"` is printed text.
        let redirect = before.strip_suffix('|').filter(|op| op.ends_with('>')).unwrap_or(before);
        if let Some(op) = redirect.strip_suffix('>').filter(|op| open_quote(command, op.len()).is_none()) {
            // Only a redirection of standard output (`>>`, `1>>`, `&>>`) carries what is printed.
            let op = op.strip_suffix('>').unwrap_or(op);
            let digits = op.len() - op.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            let word = op[..op.len() - digits].is_empty() || op[..op.len() - digits].ends_with(char::is_whitespace);
            if digits > 0 && word && &op[op.len() - digits..] != "1" {
                return false;
            }
            return !stdout_redirected(command[at + name.len()..].trim_start_matches(['"', '\'', '}']));
        }
        // The writer is the pipeline command after the last pipe outside quotes (`|` or `|&`), so a
        // `|` inside a quoted file name (`tee 'a|b' "$GITHUB_ENV"`) does not split it.
        let element = shell_separators(before).iter().rev().find(|s| s.pipe).map_or(before, |s| &before[s.end..]);
        command_word(element).is_some_and(|w| ["tee", "out-file", "add-content", "set-content"].contains(&w.to_ascii_lowercase().as_str()))
    })
}

/// Whether `rest`, the text after a redirection's target, redirects standard output again before
/// the pipeline's next command, a command separator (`;`, `&&`, `&`, a line break) or the end of
/// the group that holds it: a `>`, `>>`, `1>`, `&>` or
/// `>&2` outside quotes. A redirection of another descriptor (`2>`, `2>&1`) leaves standard output
/// where it was, and so does one of an enclosing `( … )` or `{ … }` group.
fn stdout_redirected(rest: &str) -> bool {
    let b = rest.as_bytes();
    let (mut quote, mut escaped, mut depth) = (None, false, 0usize);
    for (i, &c) in b.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == b'\\' && quote != Some(b'\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
            continue;
        }
        match c {
            b'\'' | b'"' => quote = Some(c),
            b'(' | b'{' => depth += 1,
            b')' | b'}' if depth == 0 => return false,
            b')' | b'}' => depth -= 1,
            b'|' => return false,
            // A redirection of a later command applies to that command only.
            b';' | b'\n' if depth == 0 => return false,
            b'&' if depth == 0 && b.get(i + 1) != Some(&b'>') && (i == 0 || !matches!(b[i - 1], b'>' | b'<')) => return false,
            b'>' if i == 0 || b[i - 1] != b'>' => {
                // A descriptor number counts only when it is a whole word (`2>`, not `a2>`).
                let digits = b[..i].iter().rev().take_while(|d| d.is_ascii_digit()).count();
                let from = i - digits;
                let fd = if from == 0 || b[from - 1].is_ascii_whitespace() { &rest[from..i] } else { "" };
                if fd.is_empty() || fd == "1" {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Decodes a quoted YAML `run` value so shell quote checks see the command itself.
fn workflow_scalar(line: &str) -> Option<String> {
    let (key, value) = line.split_once(':')?;
    if key != "run" || !value.starts_with(char::is_whitespace) {
        return None;
    }
    let value = value.trim();
    if let Some(value) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Some(value.replace("''", "'"));
    }
    let value = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            '0' => '\0',
            'a' => '\u{7}',
            'b' => '\u{8}',
            't' | '\t' => '\t',
            'n' => '\n',
            'v' => '\u{b}',
            'f' => '\u{c}',
            'r' => '\r',
            'e' => '\u{1b}',
            'N' => '\u{85}',
            '_' => '\u{a0}',
            'L' => '\u{2028}',
            'P' => '\u{2029}',
            c @ (' ' | '"' | '/' | '\\') => c,
            c @ ('x' | 'u' | 'U') => {
                let width = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let hex: String = chars.by_ref().take(width).collect();
                if hex.len() != width {
                    return None;
                }
                char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?
            }
            _ => return None,
        });
    }
    Some(out)
}

/// Whether the text at `from` is an argument of an `echo` or `printf` command, and that command's
/// output does not reach a `$GITHUB_ENV` writer ([`env_file_receives`]).
fn printed(line: &str, from: usize) -> bool {
    let (start, end) = shell_command(line, from);
    command_word(&line[start..from]).is_some_and(|w| matches!(w, "echo" | "printf")) && !env_file_receives(&line[start..end], from - start)
}

/// Whether the shell command that holds the word at `word` reads it as an assignment: an `export`,
/// `env`, `declare`, `local`, `readonly` or `typeset` command, or a pipeline whose `$GITHUB_ENV`
/// writer receives the word's output ([`env_file_receives`]). The setter has to be the command
/// itself, not one of its arguments (`cargo test -- env "N=x"`). A path-qualified program
/// (`/usr/bin/env`) is named by its last segment. `env` reads assignments only up to its child
/// command (`env printf '%s' "N=x"` passes the word to `printf`).
fn assigned_by_command(line: &str, word: usize) -> bool {
    let (start, end) = shell_command(line, word);
    let text = &line[start..word];
    let setter = command_word(text).is_some_and(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        // `w` is a slice of `text`, so this is where it ends there.
        let after = w.as_ptr() as usize - text.as_ptr() as usize + w.len();
        ["export", "env", "declare", "local", "readonly", "typeset"].contains(&name) && (name != "env" || env_operands(&text[after..]))
    });
    setter || env_file_receives(&line[start..end], word - start)
}

/// Whether every word of `text`, the arguments of an `env` command before a word, is an option or an
/// assignment, so `env` has not reached its child command yet. `-u` and `-C` take the next word.
fn env_operands(text: &str) -> bool {
    let mut words = shell_words(text).into_iter();
    while let Some(w) = words.next() {
        let bare = w.trim_matches(['"', '\'']);
        if matches!(bare, "-u" | "--unset" | "-C" | "--chdir") {
            words.next();
        } else if !(bare.starts_with('-') || shell_assignment(bare)) {
            return false;
        }
    }
    true
}

/// Whether `command` writes `$GITHUB_ENV` ([`writes_env_file`]) and the pipeline command that holds
/// offset `word` sends its output there: it is the writer itself, or it leaves its standard output
/// on the pipe. A redirection of standard output (`echo "N=x" > /dev/null |& tee -a
/// "$GITHUB_ENV"`) sends it elsewhere; with `|&`, Bash joins standard error to the pipe after the
/// command's own redirections.
fn env_file_receives(command: &str, word: usize) -> bool {
    if !writes_env_file(command) {
        return false;
    }
    let pipes: Vec<usize> = shell_separators(command).into_iter().filter(|s| s.pipe).map(|s| s.end).collect();
    let start = pipes.iter().copied().rfind(|&e| e <= word).unwrap_or(0);
    let end = pipes.iter().copied().find(|&e| e > word).map_or(command.len(), |e| e - if command[..e].ends_with("|&") { 2 } else { 1 });
    let element = &command[start..end];
    writes_env_file(element) || !redirects_stdout(element)
}

/// Whether a pipeline command redirects its own standard output (`> file`, `1>> file`, `&> file`,
/// `>&2`), outside quotes and outside the `( … )` and `{ … }` groups it holds.
fn redirects_stdout(element: &str) -> bool {
    let b = element.as_bytes();
    let (mut quote, mut escaped, mut depth) = (None, false, 0usize);
    for (i, &c) in b.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == b'\\' && quote != Some(b'\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
            continue;
        }
        match c {
            b'\'' | b'"' => quote = Some(c),
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = depth.saturating_sub(1),
            b'>' if depth == 0 && (i == 0 || !matches!(b[i - 1], b'>' | b'<')) => {
                // A descriptor number counts only when it is a whole word (`2>`, not `a2>`).
                let digits = b[..i].iter().rev().take_while(|d| d.is_ascii_digit()).count();
                let from = i - digits;
                let fd = if from == 0 || b[from - 1].is_ascii_whitespace() { &element[from..i] } else { "" };
                if fd.is_empty() || fd == "1" {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether a line break after `before` continues a pipeline: the text before it ends with `|` or
/// `|&` outside quotes, not with `||`.
fn ends_with_pipe(before: &[u8]) -> bool {
    let t = before.trim_ascii_end();
    let t = t.strip_suffix(b"&").filter(|t| t.ends_with(b"|")).unwrap_or(t);
    t.ends_with(b"|") && !t.ends_with(b"||") && !t.ends_with(b"\\|")
}

/// A shell control operator outside quotes: where it ends, and whether it is a pipe (`|`) rather
/// than a list separator.
struct ShellSeparator {
    end: usize,
    pipe: bool,
}

/// The control operators of a shell script outside quotes, in order. A line break counts as a list
/// separator unless a backslash continues it or it follows a pipe.
fn shell_separators(script: &str) -> Vec<ShellSeparator> {
    let bytes = script.as_bytes();
    let (mut out, mut quote, mut escaped, mut i) = (vec![], None, false, 0);
    while i < bytes.len() {
        let c = bytes[i];
        if escaped {
            escaped = false;
        } else if c == b'\\' && quote != Some(b'\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                b'\'' | b'"' => quote = Some(c),
                b'|' | b'&' if bytes.get(i + 1) == Some(&c) => {
                    out.push(ShellSeparator { end: i + 2, pipe: false });
                    i += 1;
                }
                // `2>&1`, `&>` and `>|` are redirections.
                b'&' | b'|' if i > 0 && matches!(bytes[i - 1], b'>' | b'<') => {}
                b'&' if bytes.get(i + 1) == Some(&b'>') => {}
                // Bash's `|&` pipes standard error with standard output: one pipe.
                b'|' if bytes.get(i + 1) == Some(&b'&') => {
                    out.push(ShellSeparator { end: i + 2, pipe: true });
                    i += 1;
                }
                b'|' => out.push(ShellSeparator { end: i + 1, pipe: true }),
                // A line break after a pipe continues the pipeline.
                b'\n' if ends_with_pipe(&bytes[..i]) => {}
                b';' | b'&' | b'\n' => out.push(ShellSeparator { end: i + 1, pipe: false }),
                _ => {}
            }
        }
        i += 1;
    }
    out
}

/// The command of a shell line that holds offset `at`, as `(start, end)`. It starts after the last
/// `;`, `&`, `|` or line break before `at` outside quotes. Its pipeline ends at the next `;`, `&`,
/// `||` or line break outside quotes, since `|` and Bash's `|&` pass its output on. A command
/// inside a `{ … }` or `( … )` group runs on to the group's redirection
/// (`{ echo A=1; } >> "$GITHUB_ENV"`). A backslash before a line break continues the command, so
/// does a pipe before one (`echo A=1 |` and `tee` on the next line), and `&` in a redirection
/// (`>&2`) does not end it.
fn shell_command(line: &str, at: usize) -> (usize, usize) {
    let b = line.as_bytes();
    let (mut quote, mut escaped) = (None, false);
    let (mut start, mut depth, mut floor) = (0, 0i32, 0i32);
    for (i, &c) in b.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == b'\\' && quote != Some(b'\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if q == c {
                quote = None;
            }
            continue;
        }
        match c {
            b'\'' | b'"' => quote = Some(c),
            b'{' | b'(' => depth += 1,
            b'}' | b')' => depth -= 1,
            _ => {}
        }
        if i < at {
            floor = floor.min(depth);
        }
        let redirect = c == b'&' && (i.checked_sub(1).is_some_and(|p| matches!(b[p], b'>' | b'<')) || b.get(i + 1) == Some(&b'>'));
        // The `&` of a `|&` pipe belongs to the pipe.
        let pipe = c == b'&' && i.checked_sub(1).is_some_and(|p| b[p] == b'|') && i.checked_sub(2).is_none_or(|p| b[p] != b'|');
        let continued = c == b'\n' && ends_with_pipe(&b[..i]);
        let separator = (matches!(c, b';' | b'&' | b'\n') && !redirect && !(pipe && i >= at) && !continued)
            || (c == b'|' && (i < at || b.get(i + 1) == Some(&b'|')));
        if !separator {
            continue;
        }
        if i < at {
            start = i + 1;
        } else if depth <= floor {
            return (start, i);
        }
    }
    (start, b.len())
}

fn env_assignment_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase()) && name.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The offset of the quote that is still open at `at` in a workflow line, read as
/// [`workflow_code`] reads quotes.
fn open_quote(line: &str, at: usize) -> Option<usize> {
    let (mut quote, mut escaped) = (None, false);
    for (i, c) in line[..at].char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote.is_none_or(|(q, _)| q != '\'') {
            escaped = true;
        } else if quote.is_some_and(|(q, _)| q == c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some((c, i));
        }
    }
    quote.map(|(_, i)| i)
}

/// Removes comment text outside quotes from a workflow line. A YAML comment starts at a `#` at the
/// start of the line or after whitespace; `one#two` is plain text.
fn workflow_code(line: &str) -> &str {
    let (mut quote, mut escaped, mut prev) = (None, false, None);
    for (at, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                '\'' | '"' => quote = Some(c),
                '#' if prev.is_none_or(char::is_whitespace) => return &line[..at],
                _ => {}
            }
        }
        prev = Some(c);
    }
    line
}

/// Removes comment text outside quotes from a shell script that can hold several lines (a decoded
/// `run` value): each comment ends at its line break, quotes stay open across line breaks, and a
/// `#` starts a comment only where a word starts (`one#two` and `a\ #b` are one word). A line
/// continuation outside single quotes is removed, so `MY_\` and `SAMPLES=x` on the next line give
/// `MY_SAMPLES=x`.
fn shell_code(script: &str) -> String {
    let (mut out, mut quote, mut escaped, mut comment) = (String::with_capacity(script.len()), None, false, false);
    // Whether the previous character ended a word: an unescaped space or control operator, or the
    // start of the script.
    let mut word_ended = true;
    // An escaping backslash not yet written: it is dropped when a line break follows it.
    let mut backslash = false;
    for c in script.chars() {
        let literal = escaped && !comment;
        let mut escape_start = false;
        if comment {
            comment = c != '\n';
        } else if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
            escape_start = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            match c {
                '\'' | '"' => quote = Some(c),
                '#' => comment = word_ended,
                _ => {}
            }
        }
        if escape_start {
            backslash = true;
        } else if !comment {
            if std::mem::take(&mut backslash) && !(literal && c == '\n') {
                out.push('\\');
            }
            if !(literal && c == '\n') {
                out.push(c);
            }
        }
        // A backslash and the line break after it (a line continuation) are removed and leave the
        // word state as it was; an escaped space or other character is part of the word.
        if !(escape_start || (literal && c == '\n')) {
            word_ended = !literal && (c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>'));
        }
    }
    if backslash {
        out.push('\\');
    }
    out
}

fn set_by_system(name: &str) -> bool {
    SYSTEM_ENV.contains(&name) || SYSTEM_ENV_PREFIXES.iter().any(|p| name.starts_with(p))
}

// ---- Lexing ----

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `src` with the text of comments and of string and character literals replaced by spaces (line
/// breaks and quotes kept), at the same byte offsets.
fn mask(src: &str) -> Vec<u8> {
    mask_with(src, true)
}

/// [`mask`], keeping comments when `comments` is false.
fn mask_with(src: &str, comments: bool) -> Vec<u8> {
    mask_parts(src, comments, true)
}

/// Blanks the selected comments and literal contents, preserving line breaks and literal quotes.
fn mask_parts(src: &str, comments: bool, literals: bool) -> Vec<u8> {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let next = match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = find(b, b"\n", i).unwrap_or(b.len());
                if comments {
                    blank(&mut out, i, end);
                }
                end
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = block_comment_end(b, i);
                if comments {
                    blank(&mut out, i, end);
                }
                end
            }
            b'"' => {
                let end = string_end(b, i + 1);
                if literals {
                    blank(&mut out, i + 1, end.saturating_sub(1));
                }
                end
            }
            b'\'' => {
                let end = after_char_or_lifetime(src, i);
                if literals {
                    blank(&mut out, i + 1, end.saturating_sub(1).max(i + 1));
                }
                end
            }
            c if c.is_ascii_alphabetic() || c == b'_' => after_ident(b, &mut out, i, literals),
            _ => i + 1,
        };
        i = next.max(i + 1);
    }
    out
}

fn blank(out: &mut [u8], from: usize, to: usize) {
    for c in out.iter_mut().take(to).skip(from) {
        if *c != b'\n' {
            *c = b' ';
        }
    }
}

fn block_comment_end(b: &[u8], mut i: usize) -> usize {
    let mut nest = 0usize;
    while i < b.len() {
        if b[i..].starts_with(b"/*") {
            nest += 1;
            i += 2;
        } else if b[i..].starts_with(b"*/") {
            nest = nest.saturating_sub(1);
            i += 2;
            if nest == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

/// The index after the closing quote of a `"…"` literal whose body starts at `i`.
fn string_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    (i + 1).min(b.len())
}

/// The index after a char literal (`'x'`, `'\n'`, `'\u{…}'`) at `i`, or after the quote of a
/// lifetime or label.
fn after_char_or_lifetime(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    if b.get(i + 1) == Some(&b'\\') {
        let close = (i + 3..b.len()).find(|&j| b[j] == b'\'').unwrap_or(b.len());
        return (close + 1).min(b.len());
    }
    match src.get(i + 1..).and_then(|s| s.chars().next()) {
        Some(c) if b.get(i + 1 + c.len_utf8()) == Some(&b'\'') => i + 2 + c.len_utf8(),
        _ => i + 1,
    }
}

/// Skips the identifier at `start`; a raw string prefix (`r`, `br`, `cr`) also skips the raw
/// string after it and blanks its contents when `literals` is true.
fn after_ident(b: &[u8], out: &mut [u8], start: usize, literals: bool) -> usize {
    let mut i = start;
    while i < b.len() && is_ident(b[i]) {
        i += 1;
    }
    if start > 0 && is_ident(b[start - 1]) {
        return i;
    }
    let hashes = b[i..].iter().take_while(|&&h| h == b'#').count();
    if !matches!(&b[start..i], b"r" | b"br" | b"cr") || b.get(i + hashes) != Some(&b'"') {
        return i;
    }
    let body = i + hashes + 1;
    let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
    let end = find(b, &close, body).unwrap_or(b.len());
    if literals {
        blank(out, body, end);
    }
    (end + close.len()).min(b.len())
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    find(hay, needle, 0).is_some()
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// The text of `b` from `at`, at most 1 KiB of it, up to the first byte that does not decode as
/// UTF-8.
fn utf8_from(b: &[u8], at: usize) -> &str {
    let rest = &b[at.min(b.len())..(at + 1024).min(b.len())];
    std::str::from_utf8(rest).unwrap_or_else(|e| std::str::from_utf8(&rest[..e.valid_up_to()]).unwrap_or_default())
}

/// Where the name that starts at `at` (after any whitespace, Unicode whitespace included) starts
/// and ends: letters, digits and `_`, and every other non-ASCII character that is not whitespace
/// (`vérifier`, a combining accent), since masked code holds non-ASCII text only in names. The
/// whitespace and the name can each be longer than one [`utf8_from`] window, as where a long
/// comment has been masked.
fn name_at(b: &[u8], at: usize) -> (usize, usize) {
    let mut start = at;
    loop {
        let s = utf8_from(b, start);
        let blank = s.len() - s.trim_start().len();
        if blank == 0 {
            break;
        }
        start += blank;
    }
    let mut end = start;
    loop {
        let s = utf8_from(b, end);
        let len = s.find(|c: char| !(c.is_alphanumeric() || c == '_' || (!c.is_ascii() && !c.is_whitespace()))).unwrap_or(s.len());
        end += len;
        if len == 0 || len < s.len() {
            break;
        }
    }
    (start, end)
}

/// Every start of `word` in `b[from..to]` with no identifier character on either side.
fn words(b: &[u8], word: &[u8], from: usize, to: usize) -> Vec<usize> {
    let mut out = vec![];
    let mut i = from;
    while let Some(at) = find(&b[..to.min(b.len())], word, i) {
        let before = at.checked_sub(1).and_then(|j| b.get(j)).copied().is_some_and(is_ident);
        let after = b.get(at + word.len()).copied().is_some_and(is_ident);
        if !before && !after {
            out.push(at);
        }
        i = at + 1;
    }
    out
}

/// Whether the `=` at `i` assigns (`=`, `+=`, `let x = …`), rather than being part of `==`, `!=`,
/// `<=`, `>=`, `=>` or `..=`.
fn is_assignment(b: &[u8], i: usize) -> bool {
    b.get(i) == Some(&b'=')
        && !i.checked_sub(1).and_then(|j| b.get(j)).is_some_and(|c| matches!(c, b'=' | b'!' | b'<' | b'>' | b'.'))
        && !b.get(i + 1).is_some_and(|c| matches!(c, b'=' | b'>'))
}

/// The index of the bracket closing the one at `open`.
fn matching(m: &[u8], open: usize) -> Option<usize> {
    let (o, c) = match m.get(open)? {
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        b'{' => (b'{', b'}'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (j, &ch) in m.iter().enumerate().skip(open) {
        if ch == o {
            depth += 1;
        } else if ch == c {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

/// The ranges of the top-level comma-separated parts of `m[from..to]`.
fn split_args(m: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    let (mut out, mut depth, mut start) = (vec![], 0i32, from);
    // The delimiter depth at which each open generic argument list started: a `<` or `>` inside a
    // const argument's braces (`N::<{1 << 2}>`) is an operator there, not an angle bracket.
    let mut angles: Vec<i32> = vec![];
    for (j, &ch) in m.iter().enumerate().take(to).skip(from) {
        let in_angle = angles.last() == Some(&depth);
        match ch {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'<' if in_angle || opens_angle(&m[from..j]) => angles.push(depth),
            // The `>` of a return-type arrow (`fn() -> u8`) does not close the list.
            b'>' if in_angle && (j == 0 || m[j - 1] != b'-') => {
                angles.pop();
            }
            b',' if depth == 0 && angles.is_empty() => {
                out.push((start, j));
                start = j + 1;
            }
            _ => {}
        }
    }
    if m[start..to].iter().any(|c| !c.is_ascii_whitespace()) {
        out.push((start, to));
    }
    out
}

/// Whether a `<` after `before` opens generic arguments: a turbofish (`f::<A, B>`) or a qualified
/// path at the start of an operand (`<T as Trait<A, B>>::VALUE`). A `<` after an operand is a
/// comparison, and one after another `<` is a shift.
fn opens_angle(before: &[u8]) -> bool {
    let before = before.trim_ascii_end();
    before.ends_with(b"::") || matches!(before.last(), None | Some(b'(' | b'[' | b'{' | b',' | b'&' | b'*' | b'!' | b'=' | b';'))
}

/// `b` without whitespace.
fn norm(b: &[u8]) -> String {
    String::from_utf8_lossy(&b.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect::<Vec<u8>>()).into_owned()
}

/// [`norm`], except that whitespace between two identifier characters becomes one space, so
/// `k as usize` stays three words and `kasusize` stays one. Removing the spaces gives [`norm`].
fn norm_words(b: &[u8]) -> String {
    let mut out = vec![];
    let mut gap = false;
    for &c in b {
        if c.is_ascii_whitespace() {
            gap = true;
            continue;
        }
        if gap && is_ident(c) && out.last().copied().is_some_and(is_ident) {
            out.push(b' ');
        }
        gap = false;
        out.push(c);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// [`norm`], with each cast to a primitive type (`Kind::A as u8`) written as an element of an array
/// literal (`[Kind::A][0]`): the names the operand reads still count, but the result, a primitive
/// value whatever the type of the operand, is not a [`user_value`].
fn norm_values(b: &[u8]) -> String {
    const PRIMITIVES: &[&[u8]] =
        &[b"u8", b"u16", b"u32", b"u64", b"u128", b"usize", b"i8", b"i16", b"i32", b"i64", b"i128", b"isize", b"f32", b"f64", b"bool", b"char"];
    let mut text = norm_words(b).into_bytes();
    let mut from = 0;
    // `as` as a whole word: after a space, or right after a closing delimiter (`(Kind::A)as u8`,
    // since [`norm_words`] keeps a space only between two identifier characters).
    let cast_at = |text: &[u8], from: usize| {
        (from..text.len().saturating_sub(2))
            .find(|&p| text[p..].starts_with(b"as ") && p > 0 && (text[p - 1] == b' ' || matches!(text[p - 1], b')' | b']' | b'}')))
    };
    while let Some(word) = cast_at(&text, from) {
        let at = if text[word - 1] == b' ' { word - 1 } else { word };
        let mut start = receiver_start(&text, at);
        // A unary `-` or `!` binds tighter than `as`, so it is part of the operand (`-Kind::A as i8`
        // runs `Neg` on `Kind::A`); one after an operand is a binary operator (`a - b as i8`).
        while start > 0
            && start < at
            && matches!(text[start - 1], b'-' | b'!')
            && !text[..start - 1].last().is_some_and(|&p| is_ident(p) || p >= 0x80 || matches!(p, b')' | b']' | b'}' | b'"' | b'\''))
        {
            start -= 1;
        }
        let ty = word + 3;
        let end = ty + text[ty..].iter().take_while(|&&c| is_ident(c)).count();
        if start < at && PRIMITIVES.contains(&&text[ty..end]) {
            let element: Vec<u8> = [&b"["[..], &text[start..at], b"][0]"].concat();
            from = start + element.len();
            text.splice(start..end, element);
        } else {
            from = word + 1;
        }
    }
    text.retain(|c| !c.is_ascii_whitespace());
    String::from_utf8_lossy(&text).into_owned()
}

/// Line starts, to turn byte offsets into 1-based lines.
struct Lines(Vec<usize>);

impl Lines {
    fn new(src: &str) -> Lines {
        Lines(std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect())
    }

    fn of(&self, pos: usize) -> usize {
        self.0.partition_point(|&s| s <= pos)
    }
}

// ---- Tests and calls ----

/// A test function: its name, the offsets of its first attribute and `fn`, and its body's braces.
#[derive(Debug)]
struct TestFn {
    name: String,
    /// The first attribute of the function (`#[should_panic]` can come before `#[test]`).
    attr: usize,
    fn_at: usize,
    open: usize,
    close: usize,
}

fn is_test_attr(path: &[u8]) -> bool {
    matches!(path, b"test" | b"wasm_bindgen_test" | b"test_case") || path.ends_with(b"::test") || path.ends_with(b"::test_case")
}

/// The test functions of masked source `m`.
fn tests_in(m: &[u8]) -> Vec<TestFn> {
    let mut out: Vec<TestFn> = vec![];
    let mut i = 0;
    while let Some(at) = find(m, b"#[", i) {
        i = at + 2;
        let start = skip_ws(m, at + 2);
        let end = start + m[start..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        if !is_test_attr(&m[start..end]) || !matches!(m.get(skip_ws(m, end)), Some(b']' | b'(')) {
            continue;
        }
        let Some(t) = fn_after(m, at, end) else { continue };
        if out.iter().any(|o| o.fn_at == t.fn_at) {
            continue;
        }
        i = t.open;
        out.push(t);
    }
    out
}

/// The `{` that opens the body of a `fn` whose signature continues at `from`. The body comes after
/// the signature, whose parameters, array types (`[u8; 2]`) and braced const arguments
/// (`Foo<{ N + 1 }>`) can hold `;` and braces. `None` for a declaration without a body.
fn body_open(m: &[u8], from: usize) -> Option<usize> {
    let mut open = from;
    let mut angles = 0usize;
    loop {
        match m.get(open)? {
            b'(' | b'[' => open = matching(m, open)?,
            b'<' => angles += 1,
            b'>' if m[open - 1] != b'-' => angles = angles.saturating_sub(1),
            b'{' if angles > 0 => open = matching(m, open)?,
            b'{' => return Some(open),
            b';' if angles == 0 => return None,
            _ => {}
        }
        open += 1;
    }
}

/// The function an attribute at `attr` (ending at `from`) belongs to.
fn fn_after(m: &[u8], attr: usize, from: usize) -> Option<TestFn> {
    // The attribute's arguments, and the attributes after it, can hold `;` (`#[test_case(1; "one")]`).
    let mut from = from.max(matching(m, attr + 1)? + 1);
    while m[skip_ws(m, from)..].starts_with(b"#[") {
        from = matching(m, skip_ws(m, from) + 1)? + 1;
    }
    let limit = (from + 800).min(m.len());
    let fn_at = *words(m, b"fn", from, limit).first()?;
    if m[from..fn_at].iter().any(|&c| c == b'{' || c == b';') {
        return None;
    }
    let name_start = skip_ws(m, fn_at + 2);
    // Identifiers may hold non-ASCII letters (`échec`); their UTF-8 bytes are all 0x80 or above.
    let name_end = name_start + m[name_start..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    if name_end == name_start {
        return None;
    }
    let open = body_open(m, name_end)?;
    let close = matching(m, open)?;
    // The item starts after the previous item or block opening; comments before it are masked.
    // Inner attributes (`#![…]`) there belong to the enclosing module or crate.
    let mut item = m[..attr].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
    while m[skip_ws(m, item)..].starts_with(b"#![") && skip_ws(m, item) < attr {
        item = matching(m, skip_ws(m, item) + 2)? + 1;
    }
    let attr = skip_ws(m, item).min(attr);
    Some(TestFn { name: String::from_utf8_lossy(&m[name_start..name_end]).into_owned(), attr, fn_at, open, close })
}

/// A macro call in a test: its name, offset and argument ranges.
struct MacroCall {
    name: String,
    at: usize,
    args: Vec<(usize, usize)>,
}

/// The macro calls (`name!(…)`, `name![…]`, `name!{…}`) in `m[from..to]`.
fn macro_calls(m: &[u8], from: usize, to: usize) -> Vec<MacroCall> {
    let mut out = vec![];
    let mut i = from;
    while let Some(bang) = find(&m[..to], b"!", i) {
        i = bang + 1;
        let start = (from..bang).rev().take_while(|&j| is_ident(m[j])).last().unwrap_or(bang);
        let open = skip_ws(m, bang + 1);
        if start == bang || start.checked_sub(1).is_some_and(|j| is_ident(m[j])) || !matches!(m.get(open), Some(b'(' | b'[' | b'{')) {
            continue;
        }
        let Some(close) = matching(m, open).filter(|&c| c < to) else { continue };
        out.push(MacroCall { name: String::from_utf8_lossy(&m[start..bang]).into_owned(), at: start, args: split_args(m, open + 1, close) });
    }
    out
}

fn is_assert_macro(name: &str) -> bool {
    ["assert", "debug_assert", "prop_assert"].iter().any(|p| name.starts_with(p))
}

const KEYWORDS: &[&str] = &["if", "while", "match", "for", "loop", "return", "fn", "in", "as", "let", "else", "move", "Some", "Ok", "Err"];

/// Names that helper detection ignores: too common to tell a helper from the code under test.
const COMMON: &[&str] = &[
    "new", "default", "from", "into", "get", "set", "run", "apply", "build", "make", "open", "load", "save", "parse", "read", "write", "draw",
    "render", "len", "clone", "push", "vec", "format", "json", "Box", "Arc", "Vec", "String", "main",
];

/// The names called in `m[from..to]`: functions (`name(`, also through a path), methods
/// (`.name(`), including calls with turbofish arguments, and macros (`name!`).
fn calls(m: &[u8], from: usize, to: usize) -> Vec<(String, bool)> {
    calls_at(m, from, to).into_iter().map(|(_, name, method)| (name, method)).collect()
}

/// [`calls`] with the index where each name starts.
fn calls_at(m: &[u8], from: usize, to: usize) -> Vec<(usize, String, bool)> {
    let m = &m[..to];
    let mut out = vec![];
    let mut i = from;
    while i < to {
        // Non-ASCII letters (`vérifier`) are part of a name, as in a test's own name.
        if !(m[i].is_ascii_alphabetic() || m[i] == b'_' || m[i] >= 0x80) || (i > 0 && (is_ident(m[i - 1]) || m[i - 1] >= 0x80)) {
            i += 1;
            continue;
        }
        let end = i + m[i..to].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        // Whitespace, a masked comment included, may separate a macro's name from its `!`
        // (`stringify /* note */ !(…)`); `!=` is an operator.
        let bang_at = skip_ws(m, end);
        let bang = m.get(bang_at) == Some(&b'!') && m.get(bang_at + 1) != Some(&b'=');
        let after = if bang { skip_ws(m, bang_at + 1) } else { skip_turbofish(m, skip_ws(m, end)) };
        if matches!(m.get(after), Some(b'(' | b'[' | b'{')) && (bang || m[after] == b'(') {
            let name = String::from_utf8_lossy(&m[i..end]).into_owned();
            let head = m[..i].trim_ascii_end();
            let method = head.ends_with(b".") && !head.ends_with(b"..");
            if !KEYWORDS.contains(&name.as_str()) {
                out.push((i, if bang { format!("{name}!") } else { name }, method));
            }
        }
        i = end;
    }
    out
}

/// Skips optional `::<…>` arguments and the whitespace after them.
fn skip_turbofish(m: &[u8], at: usize) -> usize {
    if !m[at..].starts_with(b"::") {
        return at;
    }
    let open = skip_ws(m, at + 2);
    if m.get(open) != Some(&b'<') {
        return at;
    }
    skip_ws(m, angle_end(m, open))
}

/// Where the angle-bracket group that opens at `open` ends, just past its `>`: generic arguments
/// or a qualified path's type (`<Producer as Make<{ 1 + 1 }>>`). Brackets inside it, const blocks
/// included, are skipped whole.
fn angle_end(m: &[u8], open: usize) -> usize {
    let (mut i, mut depth) = (open + 1, 1usize);
    while i < m.len() {
        match m[i] {
            b'<' => depth += 1,
            b'>' if m[i - 1] != b'-' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b'(' | b'[' | b'{' => i = matching(m, i).unwrap_or(m.len()),
            _ => {}
        }
        i += 1;
    }
    m.len()
}

/// Whether `name` (a call in a test) is an asserting helper.
fn is_helper_call(name: &str, method: bool, helpers: &HashSet<String>) -> bool {
    let base = name.trim_end_matches('!');
    let named = ["assert", "check", "verify", "ensure", "expect_"].iter().any(|p| base.starts_with(p));
    named || (!method && !COMMON.contains(&base) && helpers.contains(name))
}

/// Whether the masked text checks something itself: an assertion, `panic!`, `unwrap_err` or
/// `expect_err`.
fn checks_itself(m: &[u8], from: usize, to: usize) -> bool {
    let body = &m[from..to];
    contains(body, b"panic!") || rejects(body) || macro_calls(m, from, to).iter().any(|c| is_assert_macro(&c.name))
}

/// `tests.rs`, `tests_*.rs`, `*_tests.rs`, files in a `tests` or `benches` folder, and
/// `crates/testkit`.
fn is_test_file(path: &str) -> bool {
    let mut parts = path.split('/').rev();
    let file = parts.next().unwrap_or_default();
    file == "tests.rs"
        || file.starts_with("tests_")
        || file.ends_with("_tests.rs")
        || parts.any(|d| d == "tests" || d == "benches")
        || path.starts_with("crates/testkit/")
}

/// Whether a `cfg` predicate holds only in test builds: `test`, or an `all(…)` with such a
/// predicate among its arguments.
fn cfg_requires_test(pred: &[u8]) -> bool {
    let pred: Vec<u8> = pred.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
    if pred == b"test" {
        return true;
    }
    let Some(args) = pred.strip_prefix(b"all(").and_then(|a| a.strip_suffix(b")")) else { return false };
    let mut depth = 0usize;
    let mut start = 0;
    for (i, &c) in args.iter().enumerate() {
        match c {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if cfg_requires_test(&args[start..i]) {
                    return true;
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    cfg_requires_test(&args[start..])
}

/// The byte ranges of test code in a file: all of a test file, else each item under a `#[cfg(…)]`
/// that holds only in test builds ([`cfg_requires_test`]) and has a body in the file, and each
/// test function.
fn test_regions(path: &str, m: &[u8], tests: &[TestFn]) -> Vec<(usize, usize)> {
    if is_test_file(path) {
        return vec![(0, m.len())];
    }
    let mut out: Vec<(usize, usize)> = tests.iter().map(|t| (t.attr, t.close)).collect();
    for at in words(m, b"cfg", 0, m.len()) {
        let open = skip_ws(m, at + "cfg".len());
        // Whitespace and comments (masked to spaces) may separate `#`, `[` and `cfg`.
        let outer_attr = m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|b| b.trim_ascii_end().ends_with(b"#"));
        if !outer_attr || m.get(open) != Some(&b'(') {
            continue;
        }
        let Some(close) = matching(m, open) else { continue };
        let end = skip_ws(m, close + 1);
        if m.get(end) != Some(&b']') || !cfg_requires_test(&m[open + 1..close]) {
            continue;
        }
        // The item's body: the first `{` before any `;` (`mod tests;` has none here).
        let after = end + 1;
        let Some(open) = m[after..].iter().position(|&c| c == b'{' || c == b';').map(|p| p + after) else { continue };
        if let (b'{', Some(close)) = (m[open], matching(m, open)) {
            out.push((at, close));
        }
    }
    out
}

fn in_regions(regions: &[(usize, usize)], pos: usize) -> bool {
    regions.iter().any(|&(from, to)| from <= pos && pos <= to)
}

/// A function or macro in test code: its name (`name!` for a macro), whether it checks something
/// itself, and the names it calls.
type Def = (String, bool, Vec<String>);

/// For each crate of `files` ([`crate_of`]), the names of the functions and macros in its test
/// code, or in `crates/testkit`'s, that assert, panic or call one that does. Each file of `files`
/// also gets an entry under its path ([`helpers_for`]): a call in a top-level test reaches the
/// function of that name the file defines only when all its definitions are at the file's top
/// level and the file does not call that name with a path. Other names keep the crate's verdict.
pub fn asserting_helpers(files: &[(String, String)]) -> HashMap<String, HashSet<String>> {
    let mut defs: HashMap<String, Vec<Def>> = HashMap::new();
    // Each file's path, its definitions, and the names its own definitions decide.
    let mut by_file: Vec<(&str, Vec<Def>, HashSet<String>)> = vec![];
    for (path, src) in files {
        let m = mask(src);
        let regions = test_regions(path, &m, &tests_in(&m));
        let depths = brace_depths(&m);
        let mut nested = HashSet::new();
        let own: Vec<Def> = words(&m, b"fn", 0, m.len())
            .into_iter()
            .chain(words(&m, b"macro_rules", 0, m.len()))
            .filter(|&at| in_regions(&regions, at))
            .filter_map(|at| {
                let def = definition(&m, at)?;
                if depths[at] != 0 {
                    nested.insert(def.0.clone());
                }
                Some(def)
            })
            .collect();
        // A call with a path (`other::near(…)`) may reach another module's function, and calls
        // keep only the last name, so a name the file also calls with a path keeps the crate's
        // verdict. A definition below the file's top level also keeps the crate's verdict.
        let names = own.iter().map(|d| d.0.clone()).filter(|n| !nested.contains(n) && !called_with_path(&m, n)).collect();
        defs.entry(crate_of(path)).or_default().extend(own.iter().cloned());
        by_file.push((path, own, names));
    }
    let testkit = defs.get(TESTKIT).cloned().unwrap_or_default();
    let mut out: HashMap<String, HashSet<String>> = defs
        .iter()
        .map(|(krate, own)| (krate.clone(), checking(HashSet::new(), own.iter().chain(if krate == TESTKIT { &[][..] } else { &testkit[..] }))))
        .collect();
    for (path, own, names) in by_file {
        if names.is_empty() {
            continue;
        }
        let base = out.get(&crate_of(path)).map(|set| set.difference(&names).cloned().collect()).unwrap_or_default();
        out.insert(path.to_owned(), checking(base, own.iter().filter(|d| names.contains(&d.0))));
    }
    out
}

/// Whether the masked file names `name` (a function, or `name!` for a macro) after a `::` path,
/// other than in a `use` declaration that renames it (`use other::near as comparison;`). An import
/// that keeps the name can bring another module's `name` into scope.
fn called_with_path(m: &[u8], name: &str) -> bool {
    let name = name.trim_end_matches('!');
    words(m, name.as_bytes(), 0, m.len()).into_iter().any(|at| {
        let after = skip_ws(m, at + name.len());
        let renamed = m[after..].starts_with(b"as") && !m.get(after + 2).copied().is_some_and(is_ident) && {
            let mut alias = skip_ws(m, after + 2);
            if m[alias..].starts_with(b"r#") {
                alias += 2;
            }
            let alias_end = alias + m[alias..].iter().take_while(|&&c| is_ident(c)).count();
            &m[alias..alias_end] != name.as_bytes()
        };
        m[..at].trim_ascii_end().ends_with(b"::") && !(renamed && in_use(m, at))
    })
}

/// Whether the masked text at `at` is inside a `use` declaration, its groups (`use a::{b, c}`)
/// included.
fn in_use(m: &[u8], at: usize) -> bool {
    let mut depth = 0usize;
    let mut start = 0;
    for i in (0..at).rev() {
        match m[i] {
            b'}' => depth += 1,
            b'{' if depth > 0 => depth -= 1,
            b'{' if m[..i].trim_ascii_end().ends_with(b"::") => {}
            b'{' | b';' if depth == 0 => {
                start = i + 1;
                break;
            }
            _ => {}
        }
    }
    let mut s = m[start..at].trim_ascii_start();
    if let Some(rest) = s.strip_prefix(b"pub").filter(|r| !r.first().copied().is_some_and(is_ident)) {
        s = rest.trim_ascii_start();
        if s.first() == Some(&b'(') {
            s = matching(s, 0).map_or(&[][..], |close| s[close + 1..].trim_ascii_start());
        }
    }
    s.starts_with(b"use") && !s.get(3).copied().is_some_and(is_ident)
}

/// The asserting helpers a test in the file at `path` can reach: for a top-level test, the file's
/// own entry of [`asserting_helpers`] if present; otherwise, its crate's.
fn helpers_for<'a>(ctx: &'a Ctx, path: &str, top_level: bool) -> Option<&'a HashSet<String>> {
    if top_level { ctx.helpers.get(path).or_else(|| ctx.helpers.get(&crate_of(path))) } else { ctx.helpers.get(&crate_of(path)) }
}

/// The brace depth before each byte of masked text.
fn brace_depths(m: &[u8]) -> Vec<usize> {
    let mut depth = 0usize;
    m.iter()
        .map(|&c| {
            let before = depth;
            match c {
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            before
        })
        .collect()
}

/// The crate whose test helpers every crate can call.
const TESTKIT: &str = "crates/testkit";

/// `known` and the names among `defs` that check something, directly or through another of
/// `defs` or a name of `known`. Calls do not say which of several functions with one name they
/// reach, so a name counts only when every definition with that name checks.
fn checking<'a>(mut known: HashSet<String>, defs: impl Iterator<Item = &'a Def> + Clone) -> HashSet<String> {
    let mut by_name: HashMap<&str, Vec<&Def>> = HashMap::new();
    for d in defs {
        by_name.entry(d.0.as_str()).or_default().push(d);
    }
    loop {
        let checks = |d: &Def| d.1 || d.2.iter().any(|c| known.contains(c));
        let more: Vec<String> = by_name
            .iter()
            .filter(|(name, same)| !known.contains(**name) && same.iter().all(|d| checks(d)))
            .map(|(name, _)| (*name).to_owned())
            .collect();
        if more.is_empty() {
            return known;
        }
        known.extend(more);
    }
}

/// The name, kind (`true` for a macro) and body braces of the `fn` or `macro_rules!` at `at`.
fn item_at(m: &[u8], at: usize) -> Option<(&[u8], bool, usize, usize)> {
    let is_macro = m[at..].starts_with(b"macro_rules");
    let mut start = skip_ws(m, at + if is_macro { "macro_rules".len() } else { 2 });
    if is_macro {
        start = skip_ws(m, start + usize::from(m.get(start) == Some(&b'!')));
    }
    let end = start + m[start..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    if end == start {
        return None;
    }
    let open = if is_macro {
        let open = end + m[end..].iter().position(|&c| c == b'{' || c == b';')?;
        (m[open] == b'{').then_some(open)?
    } else {
        body_open(m, end)?
    };
    Some((&m[start..end], is_macro, open, matching(m, open)?))
}

/// The `fn` or `macro_rules!` at `at`.
fn definition(m: &[u8], at: usize) -> Option<Def> {
    let (name, is_macro, open, close) = item_at(m, at)?;
    let name = String::from_utf8_lossy(name).into_owned();
    let called = calls(m, open, close)
        .into_iter()
        .filter(|(_, method)| !method)
        .map(|(n, _)| n)
        .chain(
            passed_names(m, open, close).into_iter().filter(|(name, pos)| !shadows_helper(m, at, open, close, name.as_bytes(), *pos)).map(|(n, _)| n),
        )
        .collect();
    Some((if is_macro { format!("{name}!") } else { name }, checks_itself(m, open, close), called))
}

// ---- The rules ----

/// The source, its masked copy and its tests.
struct File<'a> {
    path: &'a str,
    src: &'a [u8],
    m: Vec<u8>,
    /// The brace depth before each byte of [`File::m`] ([`brace_depths`]).
    depths: Vec<usize>,
    /// [`File::m`] with the functions and macros declared inside each test blanked: declaring
    /// one does not run its body ([`executed`]).
    exec: Vec<u8>,
    lines: Lines,
    tests: Vec<TestFn>,
    /// The test code ([`test_regions`]).
    regions: Vec<(usize, usize)>,
    /// The `cfg` attributes and the items they cover ([`cfg_spans`]).
    cfgs: Vec<CfgSpan>,
}

impl File<'_> {
    fn hit(&self, at: usize, rule: Rule, test: &str, note: String) -> Hit {
        let line = self.lines.of(at);
        Hit { path: self.path.to_owned(), line, rule, test: test.to_owned(), note, first: line, last: line, gates: vec![], report_only: false }
    }

    fn test_at(&self, pos: usize) -> &str {
        self.tests.iter().find(|t| t.open <= pos && pos <= t.close).map_or("", |t| t.name.as_str())
    }

    /// The source of `from..to` without whitespace and comments between tokens; string and
    /// character literals keep their text.
    fn src_norm(&self, (from, to): (usize, usize)) -> String {
        let mut out = Vec::with_capacity(to - from);
        let mut in_literal = false;
        for i in from..to {
            let (s, m) = (self.src[i], self.m[i]);
            if m == b'"' || (m == b'\'' && !in_literal && self.m.get(i + 1) == Some(&b' ')) {
                in_literal = !in_literal;
            } else if m == b'\'' && in_literal {
                in_literal = false;
            }
            if in_literal || (m == s && !s.is_ascii_whitespace()) {
                out.push(s);
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

/// Every hit in one file, exemptions applied.
pub fn lint_file(path: &str, src: &str, ctx: &Ctx) -> Vec<Hit> {
    let m = mask(src);
    let depths = brace_depths(&m);
    let tests = tests_in(&m);
    let regions = test_regions(path, &m, &tests);
    let exec = executed(&m, &tests);
    let cfgs = cfg_spans(&m, src.as_bytes());
    let file = File { path, src: src.as_bytes(), m, depths, exec, lines: Lines::new(src), tests, regions, cfgs };
    let mut hits: Vec<Hit> = file.tests.iter().flat_map(|t| test_hits(&file, t, ctx)).collect();
    hits.extend(ignore_hits(&file));
    hits.extend(sleep_hits(&file));
    hits.extend(wall_clock_hits(&file));
    hits.extend(reads_source_hits(&file));
    let allows = allows(src, &file.m);
    hits.retain(|h| {
        let first = if h.rule == Rule::AllUnguarded { h.line } else { h.first };
        !allows.iter().any(|&(line, rule)| rule == h.rule && line + 1 >= first && line <= h.line)
    });
    hits.sort();
    hits
}

/// `m` with each `fn` and `macro_rules!` declared inside a test's body replaced by spaces, from
/// its keyword to its closing brace. A call to one stays, so it can still count as a helper call.
/// A closure or async block bound to `_` (`let _ = async { … };`, `let _ = async || { … };`), or to
/// a name the rest of the test never mentions, is never run, so its statement is replaced too.
fn executed(m: &[u8], tests: &[TestFn]) -> Vec<u8> {
    let mut out = m.to_vec();
    for t in tests {
        for at in words(m, b"fn", t.open, t.close).into_iter().chain(words(m, b"macro_rules", t.open, t.close)) {
            if let Some((_, _, _, close)) = item_at(m, at).filter(|&(_, _, _, close)| close < t.close) {
                blank(&mut out, at, close + 1);
            }
        }
        // Only a `let` statement, not the pattern of an `if let` or `while let`. Statements are
        // judged last first, and mentions are looked up in the code kept so far, so a call made
        // only inside a closure that never runs (`let _ = || run();`) does not keep `run`.
        let statements: Vec<usize> = words(m, b"let", t.open, t.close)
            .into_iter()
            .filter(|&at| m[..at].trim_ascii_end().last().is_some_and(|c| matches!(c, b'{' | b';' | b'}')))
            .collect();
        for at in statements.into_iter().rev() {
            // Non-ASCII letters (`_vérifier`) are part of the name, and Unicode whitespace is not.
            let (name, name_end) = name_at(m, at + 3);
            let name_end = name_end.min(t.close);
            let eq = skip_ws(m, name_end);
            if name_end == name || m.get(eq) != Some(&b'=') || m.get(eq + 1) == Some(&b'=') {
                continue;
            }
            let wild = &m[name..name_end] == b"_";
            let mut value = skip_ws(m, eq + 1);
            let end = statement_end(m, at);
            // Parentheses around the whole value (`(|| { … })`) do not call it; `(|| { … })()` does.
            let mut limit = end;
            // A tuple (`(|| (), { … })`) evaluates each element, so only one grouped expression is
            // unwrapped.
            while m.get(value) == Some(&b'(') {
                match matching(m, value) {
                    Some(close) if skip_ws(m, close + 1) == limit && !tuple_parts(&m[value + 1..close]) => {
                        limit = close;
                        value = skip_ws(m, value + 1);
                    }
                    _ => break,
                }
            }
            let is_async = m[value..].starts_with(b"async") && !m.get(value + 5).copied().is_some_and(is_ident);
            if is_async {
                value = skip_ws(m, value + 5);
            }
            if m[value..].starts_with(b"move") && !m.get(value + 4).copied().is_some_and(is_ident) {
                value = skip_ws(m, value + 4);
            }
            // A closure (`|…| …`, `async |…| …`, `async move |…| …`) runs only when called. An async
            // block is dropped when it is the whole value; `async { … }.await` runs it.
            let closure = m.get(value) == Some(&b'|');
            let unrun =
                closure || (is_async && m.get(value) == Some(&b'{') && matching(m, value).is_some_and(|close| skip_ws(m, close + 1) == limit));
            // A value bound to `_` is dropped; one bound to a name the rest of the test never
            // mentions is never called or awaited.
            // Calling an async closure only makes a future, so one whose futures are all dropped
            // never runs either.
            let dropped = wild
                || words(&out, &m[name..name_end], end, t.close).is_empty()
                || (is_async && closure && futures_dropped(&out, &m[name..name_end], end, t.close));
            if unrun && dropped && end < t.close {
                blank(&mut out, at, end + 1);
            }
        }
    }
    out
}

/// Whether every mention of the async closure `name` in `m[from..to]` calls it and drops the
/// future: a statement `name();`, `let _ = name();`, `drop(name());` (`std::mem::drop` included),
/// or a `let` of a name the rest never mentions.
fn futures_dropped(m: &[u8], name: &[u8], from: usize, to: usize) -> bool {
    words(m, name, from, to).into_iter().all(|p| {
        let open = skip_ws(m, p + name.len());
        let Some(close) = (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten() else { return false };
        let before = m[..p].trim_ascii_end();
        // `drop` takes the future and drops it unpolled; a wrapper such as `block_on` may run it.
        if let Some(callee) = before.strip_suffix(b"(").map(<[u8]>::trim_ascii_end)
            && let Some(path) = callee.strip_suffix(b"drop")
            && !path.last().is_some_and(|&c| is_ident(c) || c == b'.')
        {
            let after = skip_ws(m, close + 1);
            return m.get(after) == Some(&b')') && m.get(skip_ws(m, after + 1)) == Some(&b';');
        }
        let semi = skip_ws(m, close + 1);
        if m.get(semi) != Some(&b';') {
            return false;
        }
        if before.last().is_some_and(|c| matches!(c, b'{' | b';' | b'}')) {
            return true;
        }
        let Some(lhs) = before.strip_suffix(b"=").map(<[u8]>::trim_ascii_end) else { return false };
        let n = lhs.iter().rev().take_while(|&&c| is_ident(c)).count();
        let (head, bound) = lhs.split_at(lhs.len() - n);
        let head = head.trim_ascii_end();
        let is_let = head.strip_suffix(b"let").is_some_and(|h| !h.last().copied().is_some_and(is_ident));
        n > 0 && is_let && (bound == b"_" || words(m, bound, semi + 1, to).is_empty())
    })
}

/// `(line, rule)` of each exemption comment that names a rule and a reason.
/// A marker counts only inside a comment: masked (`m`) there, and kept when only literals are
/// masked.
fn allows(src: &str, m: &[u8]) -> Vec<(usize, Rule)> {
    let literals = mask_with(src, false);
    let lines = Lines::new(src);
    src.match_indices(ALLOW)
        .filter(|&(p, _)| m[p] == b' ' && literals[p] == b't')
        .filter_map(|(p, _)| {
            // The reason ends with the line, or with the block comment that holds the marker.
            let rest = src[p + ALLOW.len()..].lines().next()?.split("*/").next()?;
            let mut words = rest.split_whitespace();
            let rule = Rule::from_id(words.next()?)?;
            words.next().map(|_| (lines.of(p), rule))
        })
        .collect()
}

/// What the rules read of one test.
struct View<'a> {
    file: &'a File<'a>,
    t: &'a TestFn,
    asserts: Vec<MacroCall>,
    delegates: bool,
    checks: bool,
    should_panic: bool,
    /// An ignored test with a reason that prints what it measures ([`ignored_with_reason`],
    /// [`prints`]): a diagnostic run by hand, which has nothing to assert.
    diagnostic: bool,
}

fn test_hits(file: &File, t: &TestFn, ctx: &Ctx) -> Vec<Hit> {
    let m = &file.exec;
    let asserts: Vec<MacroCall> = macro_calls(m, t.open, t.close).into_iter().filter(|c| is_assert_macro(&c.name)).collect();
    let none = HashSet::new();
    let helpers = helpers_for(ctx, file.path, file.depths[t.attr] == 0).unwrap_or(&none);
    // Failure messages run only after an assertion has failed, so a helper there does not check.
    let messages: Vec<(usize, usize)> = asserts.iter().flat_map(|a| a.args.iter().skip(guard_arg_count(&a.name)).copied()).collect();
    let quiet = |at: usize| !messages.iter().any(|&(from, to)| from <= at && at < to);
    // A bare call of a helper's name reaches a local binding of that name where one is in scope; a
    // name that says it checks (`check_…`) counts either way.
    let delegates = calls_at(m, t.open, t.close).iter().any(|(at, n, method)| {
        n != &t.name
            && quiet(*at)
            && !(n.ends_with('!') && is_assert_macro(n))
            && is_helper_call(n, *method, helpers)
            && (*method
                || n.ends_with('!')
                || is_helper_call(n, false, &HashSet::new())
                || m[..*at].trim_ascii_end().ends_with(b"::")
                || !shadows_helper(m, t.fn_at, t.open, t.close, n.as_bytes(), *at))
    }) || passes_helper(m, t, helpers, &quiet);
    let checks = checks_itself(m, t.open, t.close);
    let should_panic = should_panic_attr(m, t.attr, t.fn_at);
    let diagnostic = ignored_with_reason(file, t.attr, t.fn_at) && prints(m, t.open, t.close);
    let v = View { file, t, asserts, delegates, checks, should_panic, diagnostic };
    let mut hits = all_unguarded(&v);
    hits.extend(self_compare(&v));
    hits.extend(early_returns(&v));
    hits.extend(env_gates(&v, ctx));
    hits.extend(census(&v, helpers));
    hits.extend(mirrors(&v));
    hits.extend(exact_pixels(&v));
    hits.extend([only_weak(&v), exit_status_only(&v), no_assertion(&v), echoes(&v), never_run(&v, ctx)].into_iter().flatten());
    hits
}

/// Whether a test's body passes an asserting helper by name as a value, an argument or a tuple
/// element (`keeping_settings(the_test_body)`, `[("case", case_body), …]`), excluding local bindings
/// and parameters that shadow helper names. Only names at offsets `counts` accepts count.
fn passes_helper(m: &[u8], t: &TestFn, helpers: &HashSet<String>, counts: &dyn Fn(usize) -> bool) -> bool {
    passed_names(m, t.open, t.close).into_iter().any(|(name, pos)| {
        counts(pos)
            && name != t.name
            && !COMMON.contains(&name.as_str())
            && helpers.contains(&name)
            && !shadows_helper(m, t.fn_at, t.open, t.close, name.as_bytes(), pos)
    })
}

/// Whether a parameter of the function at `at` (body `open..close`), or a local binding in scope at
/// `pos`, shadows the helper `name`.
fn shadows_helper(m: &[u8], at: usize, open: usize, close: usize, name: &[u8], pos: usize) -> bool {
    binds_parameter(&m[at..=open], name) || bound_at(&m[open + 1..close], name, pos - (open + 1))
}

/// Whether a binding of `name` in `body` is in scope at `pos`: a `let` from the end of its statement
/// to the end of its block (an `if let` or `while let` in its block only), a `for` pattern in the
/// loop body, a match-arm pattern inside its arm, or a closure parameter inside the closure's body.
fn bound_at(body: &[u8], name: &[u8], pos: usize) -> bool {
    let_binding(body, name, pos).is_some() || inner_binding(body, &String::from_utf8_lossy(name), pos).is_some()
}

/// The last `let` that binds `name` and is in scope at `pos`.
fn let_binding(body: &[u8], name: &[u8], pos: usize) -> Option<usize> {
    words(body, b"let", 0, pos).into_iter().rev().find(|&at| {
        let start = at + 3;
        let end = let_pattern_end(body, start);
        if !pattern_binds(body, name, start, end) {
            return false;
        }
        let head = body[..at].trim_ascii_end();
        let conditional =
            [&b"if"[..], b"while"].into_iter().any(|k| head.ends_with(k) && !head[..head.len() - k.len()].last().copied().is_some_and(is_ident));
        if conditional {
            return let_body(body, start).is_some_and(|(_, open, close)| open < pos && pos < close);
        }
        statement_end(body, at) < pos && pos < block_close(body, at)
    })
}

/// The end of the `let` pattern that starts at `end`: its `=`, its `;` or its `else`.
fn let_pattern_end(body: &[u8], mut end: usize) -> usize {
    while end < body.len() {
        if matches!(body[end], b'=' | b';')
            || (body[end..].starts_with(b"else") && !is_ident(body[end - 1]) && !body.get(end + 4).copied().is_some_and(is_ident))
        {
            break;
        }
        end = if matches!(body[end], b'(' | b'[' | b'{') { matching(body, end).map_or(body.len(), |close| close + 1) } else { end + 1 };
    }
    end
}

/// Whether the `let` pattern in `body[start..end]` binds `name`: not in its type annotation
/// (`let cb: body = …`) or as a field label (`let Row { near: _ } = …`).
fn pattern_binds(body: &[u8], name: &[u8], start: usize, end: usize) -> bool {
    let annotation = annotation_start(body, start, end);
    words(body, name, start, annotation).into_iter().any(|at| {
        let after = skip_ws(body, at + name.len());
        let label = after != annotation && body.get(after) == Some(&b':') && body.get(after + 1) != Some(&b':');
        // A path segment (`let model::near = …`) names a constant or unit struct.
        let path = body[..at].trim_ascii_end().ends_with(b"::") || body[after..].starts_with(b"::");
        !label && !path
    })
}

/// The offset of a `let` pattern's type annotation in `body[start..end]`: its `:` outside the
/// pattern's brackets (not a `::` path), or `end` when there is none.
fn annotation_start(body: &[u8], start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end {
        match body[i] {
            b'(' | b'[' | b'{' => i = matching(body, i).map_or(end, |close| close + 1),
            b':' if body.get(i + 1) == Some(&b':') => i += 2,
            b':' => return i,
            _ => i += 1,
        }
    }
    end
}

/// The innermost unclosed `(`, `[` or `{` before `at`.
fn enclosing_open(m: &[u8], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    for i in (0..at).rev() {
        match m[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth == 0 => return Some(i),
            b'(' | b'[' | b'{' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The bare identifiers, with their offsets, passed as arguments or as tuple or array elements in
/// the body between `open` and `close`. An element of a tuple, array or constructor counts only
/// where its value is kept: not in a statement of its own (`(body,);`), a `let _` or `let _name`
/// binding, or a `drop` or `forget` call.
fn passed_names(m: &[u8], open: usize, close: usize) -> Vec<(String, usize)> {
    // Non-ASCII letters (`vérifier`) are part of a name; their UTF-8 bytes are all 0x80 or above.
    let ident = |c: u8| is_ident(c) || c >= 0x80;
    let mut names = Vec::new();
    let mut at = open + 1;
    while at < close {
        if !ident(m[at]) || (at > 0 && (ident(m[at - 1]) || m[at - 1] == b'.')) {
            at += 1;
            continue;
        }
        let end = at + m[at..close].iter().take_while(|&&c| ident(c)).count();
        let before = m[..at].trim_ascii_end().last().copied();
        let after = m.get(skip_ws(m, end)).copied();
        if matches!(before, Some(b'(' | b'[' | b',')) && matches!(after, Some(b')' | b']' | b',')) && value_kept(m, open, at) {
            names.push((String::from_utf8_lossy(&m[at..end]).into_owned(), at));
        }
        at = end;
    }
    names
}

/// Whether the element at `at` is a call's argument, or sits in a tuple or array whose statement
/// keeps it ([`passed_names`]).
fn value_kept(m: &[u8], open: usize, at: usize) -> bool {
    let Some(mut group) = enclosing_open(m, at).filter(|&g| g > open) else { return false };
    // A name in a `let` or `for` pattern (`let (body,) = …`) binds a value rather than passing one.
    let from = m[open + 1..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(open + 1, |p| open + 2 + p);
    if words(m, b"let", from, at).last().is_some_and(|&l| !m[l..at].contains(&b'='))
        || words(m, b"for", from, at).last().is_some_and(|&f| words(m, b"in", f, at).is_empty())
    {
        return false;
    }
    loop {
        let head = m[..group].trim_ascii_end();
        let call = m[group] != b'{' && head.last().is_some_and(|&c| is_ident(c) || c == b'!' || c == b'>');
        let mut start = group;
        if call {
            // A call runs even when its result is dropped; constructors only store the value.
            let name = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
            let constructor = name.first().is_some_and(u8::is_ascii_uppercase) || head.ends_with(b"!") || head.ends_with(b"::new");
            if !constructor {
                return !matches!(name, b"drop" | b"forget");
            }
            start = head.len() - head.iter().rev().take_while(|&&c| is_ident(c) || matches!(c, b':' | b'!')).count();
        }
        if let Some(outer) = enclosing_open(m, group).filter(|&g| g > open && m[g] != b'{') {
            group = outer;
            continue;
        }
        let statement = m[..start].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        let statement = m[statement..start].trim_ascii();
        // `let _ = …` and `let _name = …` drop or ignore the value.
        let discarded = statement
            .strip_prefix(b"let")
            .filter(|r| r.first().is_some_and(u8::is_ascii_whitespace))
            .is_some_and(|r| r.trim_ascii_start().starts_with(b"_"));
        return !discarded && !statement.iter().all(|&c| c.is_ascii_whitespace() || c == b'&');
    }
}

/// Whether a function or closure in `body` takes a parameter that binds `name`.
fn binds_parameter(body: &[u8], name: &[u8]) -> bool {
    let binds = |from, to| {
        split_args(body, from, to).into_iter().any(|(start, end)| {
            let pattern = &body[start..end];
            let end = pattern.iter().position(|&c| c == b':').unwrap_or(pattern.len());
            !words(pattern, name, 0, end).is_empty()
        })
    };
    if words(body, b"fn", 0, body.len()).into_iter().any(|at| {
        let Some(open) = body[at + 2..].iter().position(|&c| c == b'(').map(|p| at + 2 + p) else { return false };
        matching(body, open).is_some_and(|close| binds(open + 1, close))
    }) {
        return true;
    }
    let mut at = 0;
    while at < body.len() {
        let head = body[..at].trim_ascii_end();
        let opens = head.last().is_some_and(|c| matches!(c, b'=' | b'(' | b',' | b'{' | b';'))
            || [b"move".as_slice(), b"return", b"=>"].iter().any(|word| head.ends_with(word));
        if body[at] == b'|' && opens {
            let Some(close) = body[at + 1..].iter().position(|&c| c == b'|').map(|p| at + 1 + p) else { return false };
            if binds(at + 1, close) {
                return true;
            }
            at = close;
        }
        at += 1;
    }
    false
}

/// Whether the attributes in `file.m[from..to]` include `#[ignore = "…"]` with a non-blank reason.
fn ignored_with_reason(file: &File, from: usize, to: usize) -> bool {
    let m = &file.m;
    words(m, b"ignore", from, to).into_iter().any(|at| {
        let j = skip_ws(m, at + "ignore".len());
        m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|b| b.trim_ascii_end().ends_with(b"#"))
            && m.get(j) == Some(&b'=')
            && ignore_reason(&file.src[skip_ws(m, j + 1)..]).is_some_and(|body| body.iter().any(|c| !c.is_ascii_whitespace()))
    })
}

/// Whether the masked text prints: `println!`, `eprintln!`, `print!` or `eprint!`.
fn prints(m: &[u8], from: usize, to: usize) -> bool {
    macro_calls(m, from, to).iter().any(|c| matches!(c.name.as_str(), "println" | "eprintln" | "print" | "eprint"))
}

/// Whether the attributes in `m[from..to]` include an applied `should_panic`: `#[should_panic]`,
/// `#[should_panic(…)]`, or one inside `#[cfg_attr(test, …)]`. Another `cfg_attr` predicate may
/// not hold, so it does not count.
fn should_panic_attr(m: &[u8], from: usize, to: usize) -> bool {
    let attached = words(m, b"should_panic", from, to).into_iter().any(|at| {
        let before = m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|b| b.trim_ascii_end().ends_with(b"#"));
        before && matches!(m.get(skip_ws(m, at + "should_panic".len())), Some(b']' | b'('))
    });
    attached
        || words(m, b"cfg_attr", from, to).into_iter().any(|at| {
            let open = skip_ws(m, at + "cfg_attr".len());
            let Some(close) = matching(m, open).filter(|&c| m[open] == b'(' && c < to) else { return false };
            let args = split_args(m, open + 1, close);
            let name = |&(f, t): &(usize, usize)| {
                let a = norm(&m[f..t]);
                a == "should_panic" || a.starts_with("should_panic(")
            };
            args.first().is_some_and(|&(f, t)| norm(&m[f..t]) == "test") && args.iter().skip(1).any(name)
        })
}

impl View<'_> {
    fn hit(&self, at: usize, rule: Rule, note: String) -> Hit {
        self.file.hit(at, rule, &self.t.name, note)
    }

    /// A hit at `at` whose span runs through the last line of the operand `through`, so a change to
    /// any compared operand of a multiline assertion counts; a failure message after it does not.
    fn hit_through(&self, at: usize, through: (usize, usize), rule: Rule, note: String) -> Hit {
        let mut h = self.hit(at, rule, note);
        let end = through.0 + self.file.m[through.0..through.1].trim_ascii_end().len();
        h.last = h.last.max(self.file.lines.of(end.saturating_sub(1)));
        h
    }

    /// A hit for the whole test, on its `fn` line.
    fn whole(&self, rule: Rule, note: String) -> Hit {
        let mut h = self.hit(self.t.fn_at, rule, note);
        h.first = self.file.lines.of(self.t.attr);
        h.last = self.file.lines.of(self.t.close);
        h
    }

    fn body(&self) -> &[u8] {
        &self.file.exec[self.t.open..self.t.close]
    }

    /// The masked body with assertion failure-message arguments replaced by spaces.
    fn body_without_messages(&self) -> Vec<u8> {
        let mut body = self.body().to_vec();
        for a in &self.asserts {
            for &(from, to) in a.args.iter().skip(guard_arg_count(&a.name)) {
                blank(&mut body, from - self.t.open, to - self.t.open);
            }
        }
        body
    }

    /// The first argument of an assertion, masked, without whitespace.
    fn first_arg(&self, a: &MacroCall) -> String {
        a.args.first().map(|&(f, t)| norm(&self.file.m[f..t])).unwrap_or_default()
    }
}

const PLAIN_ASSERTS: &[&str] = &["assert", "debug_assert", "prop_assert"];

/// Calls whose result says how many items a collection has.
const SIZE_CHECKS: &[&str] = &[".len()", ".is_empty()", ".count()", ".first()", ".any(", ".next()", ".last()"];

/// A size check of a plain local: its name, where its operand ends, where the local is read, and
/// the count it is compared with ([`compared_count`]).
type SizeCheck = (String, usize, usize, Option<(String, bool)>);

fn all_unguarded(v: &View) -> Vec<Hit> {
    let mut body = v.body_without_messages();
    strip_all_predicates(&mut body);
    let locals = bindings(&body);
    // Size checks of a plain local (`xs.len()`, `xs.iter().count()`), each with where its operand
    // ends and the count it compares with: one guards an `.all(…)` assertion only when no code
    // between them may shrink or replace that local, and when that count gives the assertion's
    // iterator an item (`.windows(2)` needs two).
    // Each also keeps where the local is read, for a check in the assertion that holds `.all(…)`.
    let mut direct: Vec<SizeCheck> = vec![];
    let checked = v.asserts.iter().any(|a| {
        a.args.iter().take(guard_arg_count(&a.name)).any(|&(from, to)| {
            let (from, to) = (from - v.t.open, to - v.t.open);
            let text = norm(&body[from..to]);
            let other = SIZE_CHECKS.iter().any(|g| {
                text.match_indices(g).any(|(i, _)| {
                    let head = &text[..i];
                    // An iterator over the local (`xs.iter().count()`) has the local's items.
                    let mut source = head;
                    while let Some(s) = [".iter()", ".into_iter()", ".iter_mut()"].iter().find_map(|m| source.strip_suffix(m)) {
                        source = s;
                    }
                    // A grouped receiver (`(xs).len()`) names the local inside its parentheses.
                    let closes = source.len() - source.trim_end_matches(')').len();
                    let inner = &source[..source.len() - closes];
                    let ident = inner.bytes().rposition(|c| !is_ident(c)).map_or(0, |p| p + 1);
                    // The parentheses of a call (`fallback(xs)`, `vec!(xs)`) hold an argument, not a
                    // grouped receiver; a `!` without a name before it negates (`!(xs).is_empty()`).
                    let called = |s: &[u8]| match s.last() {
                        Some(&c) if is_ident(c) || c >= 0x80 || matches!(c, b')' | b']') => true,
                        Some(b'!') => s.len() >= 2 && (is_ident(s[s.len() - 2]) || s[s.len() - 2] >= 0x80),
                        _ => false,
                    };
                    let grouped = closes > 0
                        && ident >= closes
                        && inner[..ident].ends_with(&"(".repeat(closes))
                        && !called(&inner.as_bytes()[..ident - closes]);
                    let (source, closes) = if grouped || closes == 0 { (inner, closes) } else { (source, 0) };
                    let start = if grouped { ident } else { source.bytes().rposition(|c| !is_ident(c)).map_or(0, |p| p + 1) };
                    let receiver = &source[start..];
                    let outer = if grouped { start - closes } else { start };
                    let plain = plain_local(receiver) && !source[..outer].ends_with(['.', ':']);
                    // An operand that may shrink the local after reading its size
                    // (`{ let n = xs.len(); xs.clear(); n }`) guards nothing; a change before the
                    // read (`{ xs = fetch(); xs.len() }`) is measured by it.
                    let read = format!("{}{g}", &head[start..]);
                    let kept = words(&body, receiver.as_bytes(), from, to)
                        .into_iter()
                        .filter(|&p| norm(&body[p..to]).starts_with(&read))
                        .find(|&p| !may_shrink(&body[..to], receiver.as_bytes(), p + receiver.len()));
                    if let (true, Some(read_at)) = (plain, kept) {
                        // The comparison reads the whole grouped expression (`(xs).len() == 2`).
                        let whole = format!("{}{g}", &head[outer..]);
                        let count = compared_count(a, &body, v.t.open, (&text[..outer], &text[i + g.len()..]), &whole, false);
                        direct.push((receiver.to_owned(), to, read_at, count));
                    }
                    !plain
                })
            });
            // A saved count (`let n = xs.len(); assert_eq!(n, 2);`) guards `xs` like a direct check.
            for (source, name, p, exact) in counted_locals(&body, &locals, from, to) {
                let around = (norm(&body[from..p]), norm(&body[p + name.len()..to]));
                let count = compared_count(a, &body, v.t.open, (&around.0, &around.1), &name, exact);
                direct.push((source, to, p, count));
            }
            other
        })
    });
    let sizes = Sizes { file: &v.file.m, consts: OnceCell::new(), src: v.file.src, open: v.t.open, cond: RefCell::default() };
    if checked {
        return vec![];
    }
    v.asserts
        .iter()
        .filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str()))
        .filter(|a| {
            let at = a.at - v.t.open;
            let (any_item, item_roots) = first_item_guard(&body, &sizes, at);
            if any_item {
                return false;
            }
            let end = a.args.last().map_or(at, |&(_, to)| to - v.t.open);
            let cond = v.first_arg(a);
            // The body offset of each byte of `cond`, which has no whitespace.
            let offsets: Vec<usize> = a
                .args
                .first()
                .map(|&(f, t)| (f..t).filter(|&k| !v.file.m[k].is_ascii_whitespace()).map(|k| k - v.t.open).collect())
                .unwrap_or_default();
            // Each `.all(…)` with the local its receiver starts from, the items it needs, and where
            // it is called. An `.all(…)` inside another one's predicate reads an item, not a local.
            let mut predicate_end = 0;
            let alls: Vec<(Option<&str>, usize, usize)> = cond
                .match_indices(".all(")
                .filter(|&(i, _)| {
                    let outer = i >= predicate_end;
                    if outer {
                        predicate_end = matching(cond.as_bytes(), i + 4).unwrap_or(cond.len());
                    }
                    outer
                })
                .map(|(i, _)| {
                    let (receiver, need) = receiver_need(&cond[..i], &sizes);
                    (chain_root(receiver), need, offsets.get(i).copied().unwrap_or(at))
                })
                .collect();
            // A size check guards an `.all(…)` over the same local when it gives enough items. A check
            // before the assertion holds while nothing between them shrinks or replaces the local; a
            // check inside it, or after it, while nothing between the read and the `.all(…)` changes
            // its item count at all (`xs.push(1)` included).
            let guards = |root: Option<&str>, need: usize, call: usize| {
                // An item read by a numeric index or a first-item unwrap shows that its own local has
                // that many items (`xs[1]` shows two, enough for `.windows(2)`).
                if root.is_some_and(|r| item_roots.iter().any(|(n, items)| n == r && *items >= need)) {
                    return true;
                }
                direct.iter().any(|(name, to, read_at, count)| {
                    // A strict bound past `usize::MAX` (`xs.len() > usize::MAX`) cannot hold, so it
                    // guards nothing.
                    let least = match count.as_ref().map(|(c, strict)| (sizes.count(c), strict)) {
                        Some((Some(n), strict)) => match n.checked_add(usize::from(*strict)) {
                            Some(least) => least.max(1),
                            None => return false,
                        },
                        _ => 1,
                    };
                    let unchanged = if *to < at {
                        !may_shrink(&body[..at], name.as_bytes(), *to)
                    } else if *to <= end {
                        let (from, until) = if *read_at < call { (read_at + name.len(), call) } else { (call, *read_at) };
                        // A check joined to the `.all(…)` by `||` need not hold for the assertion to
                        // pass (`xs.len() >= 2 || xs.windows(2).all(valid)`).
                        !may_change(&body[..until], name.as_bytes(), from, false) && !joined_by_or(&body[from.min(until)..until])
                    } else {
                        !may_change(&body[..*to], name.as_bytes(), end, false)
                    };
                    root.is_none_or(|r| r == name) && least >= need && unchanged
                })
            };
            if alls.is_empty() {
                return item_roots.is_empty() && !guards(None, 1, at);
            }
            !alls.iter().all(|&(root, need, call)| root.is_some() && guards(root, need, call))
        })
        .filter(|a| {
            let cond = v.first_arg(a);
            let lits = a.args.first().map(|&(from, to)| literals_in(v.file.src, &v.file.m, from, to)).unwrap_or_default();
            *sizes.cond.borrow_mut() = (cond.as_ptr() as usize, cond.clone(), lits);
            unguarded_all(&cond, &v.file.m[v.t.open..a.at], &sizes)
        })
        .map(|a| {
            let mut h = v.hit(a.at, Rule::AllUnguarded, format!("{}!(…all(…)) with no length or emptiness check in the test", a.name));
            h.first = v.file.lines.of(v.t.attr);
            h.last = v.file.lines.of(v.t.close);
            h
        })
        .collect()
}

/// Whether `b` holds a `||` outside the brackets that open inside it, so the code before it and
/// the code after it are alternatives.
fn joined_by_or(b: &[u8]) -> bool {
    let mut depth = 0i32;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'|' if depth <= 0 && b.get(i + 1) == Some(&b'|') => return true,
            _ => {}
        }
    }
    false
}

/// The plain local a method chain at the end of `text` starts from: `xs` of `{let ok=xs.windows(2)`,
/// or `None` for a chain that starts from a call, a path or a field.
fn chain_root(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    let mut at = b.len();
    while at > 0 {
        match b[at - 1] {
            b')' | b']' => {
                let mut depth = 0usize;
                let mut k = at;
                while k > 0 {
                    k -= 1;
                    match b[k] {
                        b')' | b']' => depth += 1,
                        b'(' | b'[' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if depth != 0 {
                    return None;
                }
                at = k;
            }
            c if name_byte(c) || c == b'.' => at -= 1,
            _ => break,
        }
    }
    let chain = &text[at..];
    let n = chain.bytes().take_while(|&c| name_byte(c)).count();
    let root = &chain[..n];
    let called = chain[n..].starts_with('(');
    (plain_local(root) && !called && !text[..at].ends_with(':')).then_some(root)
}

/// The count that the size check `read` (`xs.len()`) is compared with in a guard operand of `a`,
/// given the operand's text `around` the read: the other operand of an equality assertion whose
/// operand is the read alone, or the name or number right of `==`, `>=` or `>` (left of `==`, `<=`
/// or `<`). Only `.len()` and `.count()` give a count, or a `saved` local that holds one. The flag is true for a strict bound (`>`,
/// `<`), where the collection holds at least one item more than the count.
fn compared_count(a: &MacroCall, body: &[u8], open: usize, around: (&str, &str), read: &str, saved: bool) -> Option<(String, bool)> {
    if !(saved || read.ends_with(".len()") || read.ends_with(".count()")) {
        return None;
    }
    let (before, after) = around;
    if before.is_empty() && after.is_empty() {
        return a
            .name
            .ends_with("_eq")
            .then(|| a.args.iter().take(2).map(|&(from, to)| norm(&body[from - open..to - open])).find(|o| o != read))?
            .map(|c| (c, false));
    }
    let token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == ':';
    let right = ["==", ">=", ">"]
        .iter()
        .find_map(|op| after.strip_prefix(op).map(|r| (r, *op == ">")))
        .map(|(r, strict)| (&r[..r.find(|c: char| !token(c)).unwrap_or(r.len())], strict));
    let left = ["==", "<=", "<"]
        .iter()
        .find_map(|op| before.strip_suffix(op).map(|l| (l, *op == "<")))
        .map(|(l, strict)| (&l[l.rfind(|c: char| !token(c)).map_or(0, |p| p + 1)..], strict));
    right.or(left).map(|(c, strict)| (c.to_owned(), strict))
}

/// A loop over a whole table (`for x in TABLE`, `for c in Color::ALL`, `assert!(presets().iter().all(…))`)
/// whose assertions only check presence, non-emptiness or a round trip.
fn census(v: &View, helpers: &HashSet<String>) -> Vec<Hit> {
    let m = &v.file.exec;
    // Failure messages run only after an assertion has failed, so a check there does not count.
    let unmessaged = v.body_without_messages();
    let helpers_in = |from: usize, to: usize| -> Vec<String> {
        let (f, t) = (from - v.t.open, to - v.t.open);
        let unevaluated = stringify_args(&unmessaged, f, t);
        calls_at(&unmessaged, f, t)
            .into_iter()
            .filter(|(at, n, method)| {
                !(n.ends_with('!') && is_assert_macro(n))
                    && is_helper_call(n, *method, helpers)
                    && !unevaluated.iter().any(|&(o, c)| o < *at && *at < c)
            })
            .map(|(_, n, _)| n)
            .collect()
    };
    let weak_in = |from: usize, to: usize, var: &str| {
        let inside: Vec<&MacroCall> = v.asserts.iter().filter(|a| a.at > from && a.at < to).collect();
        let body = &unmessaged[from - v.t.open..to - v.t.open];
        // A helper counts only where it runs whenever the assertions pass, not after an `||`.
        let (f, t) = (from + 1 - v.t.open, to - v.t.open);
        let helper_runs = calls_at(&unmessaged, f, t).into_iter().any(|(at, n, method)| {
            !(n.ends_with('!') && is_assert_macro(&n)) && is_helper_call(&n, method, helpers) && runs_with_assertion(&unmessaged, f, t, at)
        });
        !helper_runs
            && !rejects(body)
            && !inside.is_empty()
            && inside.iter().all(|a| weak_census_check(&a.name, &a.args.iter().map(|&(f, t)| norm_words(&m[f..t])).collect::<Vec<_>>(), var))
    };
    for at in words(m, b"for", v.t.open, v.t.close) {
        let Some(&kw) = words(m, b"in", at, v.t.close).first() else { continue };
        let Some(open) = loop_open(m, kw + 2, v.t.close) else { continue };
        let Some(close) = matching(m, open) else { continue };
        let pattern = String::from_utf8_lossy(&m[at + 3..kw]);
        let var = pattern.split_whitespace().last().unwrap_or("").trim_start_matches('&');
        // A `break` in the body can end the loop before it reaches every entry.
        // An asserting helper in the loop source runs for every entry, like one in the body.
        if whole_table(&norm(&m[kw + 2..open]))
            && helpers_in(kw + 2, open).is_empty()
            && words(m, b"break", open, close).is_empty()
            && weak_in(open, close, var)
            && !feeds_entry(&unmessaged, &pattern, open + 1 - v.t.open, close - v.t.open)
        {
            return vec![v.whole(Rule::Census, "loops over every entry of a table and checks only presence or a round trip".into())];
        }
    }
    for a in v.asserts.iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())) {
        let called = a.args.first().map(|&(f, t)| helpers_in(f, t)).unwrap_or_default();
        if census_condition(&v.first_arg(a), 0, &called) == (true, true) {
            return vec![v.whole(Rule::Census, "checks .all(…) over every entry of a table for presence only".into())];
        }
    }
    vec![]
}

/// Calls that read or look up a value rather than compute one, so passing the entry to one of them
/// together with other state does not make the loop a behavior table.
const LOOKUPS: &[&str] = &[
    "contains",
    "contains_key",
    "starts_with",
    "ends_with",
    "get",
    "get_mut",
    "iter",
    "into_iter",
    "any",
    "find",
    "position",
    "binary_search",
    "eq",
    "ne",
    "find_map",
];

/// The lowercase names a `for` or `let` pattern binds. A field label (`Row { c: other }`) binds
/// the name after it.
fn pattern_names(pattern: &str) -> impl Iterator<Item = String> + '_ {
    let b = pattern.as_bytes();
    pattern
        .match_indices(|c: char| c.is_ascii_alphanumeric() || c == '_')
        .filter(move |&(at, _)| at == 0 || !is_ident(b[at - 1]))
        .map(move |(at, _)| (at, at + b[at..].iter().take_while(|&&c| is_ident(c)).count()))
        .filter(move |&(at, end)| {
            // Inside braces, `name:` labels a field; outside them it starts a type (`let x: u32`).
            let in_braces = b[..at].iter().filter(|&&c| c == b'{').count() > b[..at].iter().filter(|&&c| c == b'}').count();
            let next = end + b[end..].iter().take_while(|c| c.is_ascii_whitespace()).count();
            // A path segment (`entry::Row { .. }`, `Kind::empty`) names a module or an item.
            let path = b[next..].starts_with(b"::") || pattern[..at].trim_end().ends_with("::");
            !path && (!in_braces || b.get(next) != Some(&b':') || b.get(next + 1) == Some(&b':'))
        })
        .map(move |(at, end)| &pattern[at..end])
        .filter(|w| !matches!(*w, "" | "_" | "mut" | "ref") && w.starts_with(|c: char| c.is_ascii_lowercase() || c == '_'))
        .map(str::to_owned)
}

/// Whether the body `b[from..to]` of a loop whose pattern is `pattern` feeds the entry into a
/// computation with other inputs: a call (not one of [`LOOKUPS`], nor a macro) whose receiver and
/// arguments include a value read from the entry and another value that is not a literal, such as
/// `app.run("…", json!({"id": id}))`, `export(&doc, &Options { level, .. })` or `check(SCHEMA, &params)`
/// with `params` bound from the entry inside the loop. Such a loop runs, renders or writes something
/// for each entry, so it is a table of behavior cases. A call that takes the entry alone (`menu(c)`,
/// `Kind::from_id(k.id())`) is still a lookup.
fn feeds_entry(b: &[u8], pattern: &str, from: usize, to: usize) -> bool {
    // The names that hold the entry, each from the end of its binding to the end of its block.
    let mut derived: Vec<(String, usize, usize)> = pattern_names(pattern).map(|n| (n, from, to)).collect();
    // Where a binding does not read the entry, the name holds another value until its scope ends.
    let mut shadows: Vec<(String, usize, usize)> = vec![];
    let mut empty_bodies = vec![];
    for at in words(b, b"for", from, to) {
        let Some(&kw) = words(b, b"in", at + 3, to).first() else { continue };
        let Some(open) = loop_open(b, kw + 2, to) else { continue };
        let Some(close) = matching(b, open).filter(|&c| c < to) else { continue };
        if literal_source_yields(&b[at..open]) == Some(false) {
            empty_bodies.push((open, close));
        }
        shadows.extend(pattern_names(&String::from_utf8_lossy(&b[at + 3..kw])).map(|n| (n, open + 1, close)));
    }
    // Simple closure parameters shadow captures in both block and expression bodies.
    for at in from..to {
        if b[at] != b'|' || b.get(at + 1) == Some(&b'|') {
            continue;
        }
        // `move` and `async` may come before the parameters (`async |mut c: Command| …`).
        let text = String::from_utf8_lossy(b[from..at].trim_ascii_end());
        let head = strip_closure_keywords(&text).0.as_bytes();
        if !head.is_empty() && !matches!(head.last(), Some(b'=' | b'(' | b',' | b'{' | b';')) {
            continue;
        }
        let Some(end) = closure_params_end(b, at, to) else { continue };
        let mut until = closure_body_start(b, end, to);
        if b.get(until) == Some(&b'{') {
            until = matching(b, until).unwrap_or(to).min(to);
        } else {
            while until < to && !matches!(b[until], b',' | b';' | b')' | b']' | b'}') {
                until = if matches!(b[until], b'(' | b'[' | b'{') { matching(b, until).unwrap_or(to) + 1 } else { until + 1 };
            }
        }
        // Each parameter binds the names before its type.
        let params = String::from_utf8_lossy(&b[at + 1..end]).into_owned();
        let names: Vec<String> = closure_param_patterns(&params).into_iter().flat_map(|p| pattern_names(p).collect::<Vec<_>>()).collect();
        shadows.extend(names.into_iter().map(|n| (n, at + 1, until)));
    }
    // The scopes of nested loop patterns and closure parameters, where an assignment to the name
    // changes that binding and not the entry.
    let nested_bindings = shadows.clone();
    // A field access (`options.c`), a path segment (`defaults::c`) or a field label (`Row { c: x }`)
    // names a field or an item, not the binding.
    let is_field = |at: usize, len: usize| {
        b[..at].trim_ascii_end().last() == Some(&b'.') || b[..at].trim_ascii_end().ends_with(b"::") || {
            let next = skip_ws(b, at + len);
            b.get(next) == Some(&b':') && b.get(next + 1) != Some(&b':')
        }
    };
    let live = |f: usize, t: usize, names: &[(String, usize, usize)], shadows: &[(String, usize, usize)]| {
        names.iter().any(|(n, since, until)| {
            words(b, n.as_bytes(), f.max(*since), t.min(*until))
                .into_iter()
                .any(|at| !is_field(at, n.len()) && !shadows.iter().any(|(s, a, z)| s == n && *a <= at && at < *z))
        })
    };
    let let_eq = |at: usize| {
        (at + 3..to).find(|&i| b[i] == b'=' && !matches!(b.get(i + 1), Some(b'=' | b'>')) && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>'))
    };
    // An assignment that starts a statement (`input = fallback();`) changes what the name holds
    // until the end of the block that declares it.
    let assignments: Vec<(usize, usize)> = (from + 1..to)
        .filter(|&i| {
            b[i] == b'='
                && !matches!(b.get(i + 1), Some(b'=' | b'>'))
                && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^')
        })
        .filter_map(|eq| {
            let name_end = from + b[from..eq].trim_ascii_end().len();
            let mut at = name_end;
            while at > from && is_ident(b[at - 1]) {
                at -= 1;
            }
            let before = b[from..at].trim_ascii_end();
            (at < name_end && !b[at].is_ascii_digit() && (before.is_empty() || matches!(before.last(), Some(b';' | b'{' | b'}')))).then_some((at, eq))
        })
        .collect();
    // Where the value of the initializer or assigned value after the `=` at `eq` starts. A block
    // gives the value of its tail (`{ prepare(); c }`).
    let value_start = |eq: usize, end: usize| {
        let init = skip_ws(b, eq + 1);
        let Some(close) = matching(b, init).filter(|&close| b[init] == b'{' && b[close + 1..end].trim_ascii().is_empty()) else { return eq + 1 };
        let mut i = init + 1;
        let mut value = i;
        while i < close {
            match b[i] {
                b'(' | b'[' | b'{' => i = matching(b, i).unwrap_or(close),
                b';' => value = i + 1,
                _ => {}
            }
            i += 1;
        }
        value
    };
    let mut steps: Vec<(usize, Option<usize>)> = words(b, b"let", from, to).into_iter().map(|at| (at, None)).collect();
    steps.extend(assignments.into_iter().map(|(at, eq)| (at, Some(eq))));
    steps.sort_unstable();
    // Names bound or assigned inside the loop from the entry count as the entry.
    for (at, assigned) in steps {
        if let Some(eq) = assigned {
            let name = String::from_utf8_lossy(b[at..eq].trim_ascii_end()).into_owned();
            // A block's tail (`{ input = c }`) ends at the block's close.
            let end = statement_end(&b[..to], eq).min(block_close(b, at));
            let until = words(b, b"let", from, at)
                .into_iter()
                .filter(|&l| block_close(b, l) > at)
                .filter(|&l| let_eq(l).is_some_and(|e| pattern_names(&String::from_utf8_lossy(&b[l + 3..e])).any(|n| n == name)))
                .map(|l| (l, block_close(b, l).min(to)))
                .chain(
                    nested_bindings
                        .iter()
                        .filter(|(n, since, until)| *n == name && *since <= at && at < *until)
                        .map(|(_, since, until)| (*since, *until)),
                )
                .max_by_key(|&(since, _)| since)
                .map_or(to, |(_, until)| until);
            // Assignments in async blocks that are not awaited, or in closures that nothing calls,
            // do not run; conditional assignments do not make aliases.
            if in_async_block(b, from, at) || !runs_with_assertion_within(b, from, to, at, &[], true) {
                continue;
            }
            // Assignments to a capture in a move closure or an `async move` block change the
            // block's own copy, so they end at the block and leave the outer binding unchanged.
            let until =
                move_closure_copy_end(b, from, to, at, &name).into_iter().chain(async_move_copy_end(b, from, at, &name)).fold(until, usize::min);
            if live(value_start(eq, end), end, &derived, &shadows) {
                if !runs_with_assertion(b, from, to, at) {
                    continue;
                }
                // Assigning the entry again ends what earlier assignments in the same scope stored,
                // and suspends the shadows of outer bindings of the name until this binding's scope ends.
                let mut resumed = vec![];
                for s in shadows.iter_mut().filter(|s| s.0 == name && s.1 <= at && at < s.2 && s.2 >= until) {
                    if until < s.2 {
                        resumed.push((s.0.clone(), until, s.2));
                    }
                    s.2 = end;
                }
                shadows.extend(resumed);
                derived.push((name, end, until));
            } else if derived.iter().any(|(d, _, _)| *d == name) && !empty_bodies.iter().any(|&(open, close)| open < at && at < close) {
                shadows.push((name, end, until));
            }
            continue;
        }
        let Some(eq) = let_eq(at) else {
            continue;
        };
        // `if let` and `while let` end their initializer at the conditional's block.
        let conditional = [b"if".as_slice(), b"while"].iter().any(|kw| b[from..at].trim_ascii_end().ends_with(kw));
        let end = if conditional { (eq..to).find(|&i| b[i] == b'{').unwrap_or(to) } else { statement_end(&b[..to], eq) };
        let value = if conditional { eq + 1 } else { value_start(eq, end) };
        let names: Vec<String> = pattern_names(&String::from_utf8_lossy(&b[at + 3..eq])).collect();
        if live(value, end, &derived, &shadows) {
            // Rebinding from the entry suspends earlier shadows until this block ends.
            let until = block_close(b, at).min(to);
            let mut resumed = vec![];
            for s in shadows.iter_mut().filter(|s| names.contains(&s.0) && s.1 <= at && at < s.2) {
                if until < s.2 {
                    resumed.push((s.0.clone(), until, s.2));
                }
                s.2 = end;
            }
            shadows.extend(resumed);
            derived.extend(names.into_iter().map(|n| (n, end, until)));
        } else {
            let until = block_close(b, at).min(to);
            shadows.extend(names.into_iter().filter(|n| derived.iter().any(|(d, _, _)| d == n)).map(|n| (n, end, until)));
        }
    }
    let reads = |f: usize, t: usize| live(f, t, &derived, &shadows);
    let literal = |s: &[u8]| {
        let s = norm(s);
        let s = s.trim_start_matches(['&', '*']);
        // String, byte and raw literals keep their prefix after masking (`r"…"`, `b'…'`, `br#"…"#`).
        let s = match s.find(['"', '\'']) {
            Some(q) if q <= 3 && s[..q].bytes().all(|c| matches!(c, b'b' | b'c' | b'r' | b'#')) => &s[q..],
            _ => s,
        };
        // A closure only shapes the call on the entry (`.map(|x| …)`); it is not another input.
        // A minus sign makes a literal only in front of a number (`-2`, not `-offset`).
        let s = s.strip_prefix('-').unwrap_or(s);
        let mut start = 0;
        let mut operands = 0;
        let mut numeric = true;
        for (i, c) in s.char_indices().chain([(s.len(), '+')]) {
            let range = c == '.' && (s.as_bytes().get(i + 1) == Some(&b'.') || s[..i].ends_with('.')) || c == '=' && s[..i].ends_with("..");
            if !range && !matches!(c, '+' | '-' | '*' | '/' | '%' | '<' | '>' | '&' | '|' | '^' | '(' | ')') {
                continue;
            }
            let head = &s[start..i];
            if i < s.len()
                && matches!(c, '+' | '-')
                && head
                    .strip_suffix(['e', 'E'])
                    .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()) && n.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'_' | b'.')))
            {
                continue;
            }
            if !head.is_empty() {
                operands += 1;
                numeric &= numeric_literal(head);
            }
            start = i + c.len_utf8();
        }
        let numeric = numeric && operands > 0;
        s.is_empty() || s.starts_with(['"', '\'', '|']) || s.starts_with("move|") || numeric || matches!(s, "true" | "false" | "None")
    };
    // The arguments of `stringify!` are not evaluated, so a call there does not run.
    let unevaluated: Vec<(usize, usize)> =
        calls_at(b, from, to).iter().filter(|(_, name, _)| name == "stringify!").filter_map(|&(p, _, _)| macro_args(b, p)).collect();
    (from..to).filter_map(|i| (b[i] == b'(' && i > from).then(|| call_name_end(b, from, i)).flatten().map(|e| (i, e))).any(|(open, name_end)| {
        let mut start = name_end;
        while start > from && is_ident(b[start - 1]) {
            start -= 1;
        }
        let name = String::from_utf8_lossy(&b[start..name_end]);
        if start == name_end
            || LOOKUPS.contains(&name.as_ref())
            || b[start].is_ascii_digit()
            || unevaluated.iter().any(|&(o, c)| o < start && start < c)
            || !runs_with_assertion(b, from, to, start)
        {
            return false;
        }
        let Some(close) = matching(b, open).filter(|&c| c < to) else { return false };
        let args = split_args(b, open + 1, close);
        let mut inputs = args.clone();
        if start > from && b[start - 1] == b'.' {
            // The receiver: the chain of names, calls and indexing before the dot.
            let mut r = start - 1;
            while r > from {
                match b[r - 1] {
                    c if is_ident(c) || c == b'.' => r -= 1,
                    // A chain rustfmt splits over lines continues with a `.` after the line break.
                    c if c.is_ascii_whitespace() && b[r..start].iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'.') => r -= 1,
                    b')' | b']' => match (from..r - 1).rev().find(|&o| matching(b, o) == Some(r - 1)) {
                        Some(o) => r = o,
                        None => break,
                    },
                    _ => break,
                }
            }
            inputs.push((r, start - 1));
        }
        let fed = inputs.iter().any(|&(f, t)| reads(f, t));
        // A lookup or parse on a table (`registry.lookup(k)`) takes the table as its receiver; only
        // another argument (`u.parse(&text)`) makes it a computation.
        let others = if ROUND_TRIP.contains(&name.as_ref()) { &args } else { &inputs };
        let other = others.iter().any(|&(f, t)| !literal(&b[f..t]) && !reads(f, t));
        fed && other
    })
}

/// Whether the whitespace-free `s` is one numeric literal (`1`, `0x1F`, `2.5f32`, `1_000`, `1e-3`), not
/// an expression that starts with one (`1+offset`, `1..limit`).
fn numeric_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let radix = match b.get(..2) {
        Some(b"0x") => 16,
        Some(b"0o") => 8,
        Some(b"0b") => 2,
        _ => 10,
    };
    let mut i = if radix == 10 { 0 } else { 2 };
    let mut digits = 0;
    while let Some(&c) = b.get(i) {
        if (c as char).is_digit(radix) {
            digits += 1;
        } else if c != b'_' {
            break;
        }
        i += 1;
    }
    if digits == 0 || !b.first().is_some_and(u8::is_ascii_digit) {
        return false;
    }
    if radix == 10 {
        if b.get(i) == Some(&b'.') {
            i += 1;
            if i < b.len() && !b[i].is_ascii_digit() {
                return false;
            }
            while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
                i += 1;
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            i += 1;
            if matches!(b.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            let mut digits = 0;
            while let Some(&c) = b.get(i) {
                if c.is_ascii_digit() {
                    digits += 1;
                } else if c != b'_' {
                    break;
                }
                i += 1;
            }
            if digits == 0 {
                return false;
            }
        }
    }
    matches!(&s[i..], "" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64")
}

/// The value of an integer literal such as `3`, `-4`, `1_000`, `2u8` or `0x1F`.
fn integer_literal(s: &str) -> Option<i128> {
    let (sign, digits) = s.strip_prefix('-').map_or((1, s), |rest| (-1, rest));
    let (radix, unprefixed) = [("0x", 16), ("0o", 8), ("0b", 2)]
        .iter()
        .find_map(|&(prefix, radix)| digits.strip_prefix(prefix).map(|rest| (radix, rest)))
        .unwrap_or((10, digits));
    let body = ["u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize"]
        .iter()
        .find_map(|suffix| unprefixed.strip_suffix(suffix))
        .unwrap_or(unprefixed);
    if !numeric_literal(digits) || body.is_empty() || !body.chars().all(|c| c.is_digit(radix) || c == '_') {
        return None;
    }
    i128::from_str_radix(&body.replace('_', ""), radix).ok().map(|n| sign * n)
}

/// The text after the last `let` keyword in `head` that a binding follows (`let x`, `let(x)`,
/// `let[x]`, `let&x`, not the `let` inside a name such as `inlet_fn`).
fn after_let(head: &str) -> Option<&str> {
    let b = head.as_bytes();
    head.match_indices("let")
        .map(|(at, _)| at)
        .filter(|&at| (at == 0 || !is_ident(b[at - 1])) && opens_let_pattern(&head[at + 3..]))
        .last()
        .map(|at| &head[at + 3..])
}

/// Whether `rest`, the text right after a `let` keyword, starts its pattern: whitespace, or a
/// tuple, slice or reference pattern written without a space (`let(x)`, `let[x]`, `let&x`).
fn opens_let_pattern(rest: &str) -> bool {
    rest.starts_with(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '&'))
}

/// The function matches a `block_on` callee in `head`, including grouping and turbofish arguments.
/// Longer names such as `discard_block_on` and `déblock_on` do not match.
fn ends_with_block_on(head: &[u8]) -> bool {
    callee_path(head).is_some_and(|path| path.parts.first().is_some_and(|name| *name == b"block_on"))
}

struct CalleePath<'a> {
    name: usize,
    parts: Vec<&'a [u8]>,
    method: bool,
    complete: bool,
}

fn callee_path(head: &[u8]) -> Option<CalleePath<'_>> {
    let trim_end = |from, to| std::str::from_utf8(head.get(from..to)?).ok().map(|text| from + text.trim_end().len());
    let (mut from, mut to) = (0, head.len());
    loop {
        to = from + turbofish_head(&head[from..trim_end(from, to)?]).len();
        if to == from {
            return None;
        }
        if head[to - 1] != b')' {
            break;
        }
        let open = (from..to - 1).rev().find(|&open| head[open] == b'(' && matching(head, open) == Some(to - 1))?;
        if head[from..trim_end(from, open)?].last().copied().is_some_and(|c| is_ident(c) || c >= 0x80 || matches!(c, b')' | b']' | b'>')) {
            return None;
        }
        from = open + 1;
        to -= 1;
    }
    let mut parts = vec![];
    let mut name = None;
    loop {
        let end = from + turbofish_head(&head[from..trim_end(from, to)?]).len();
        let end = trim_end(from, end)?;
        let len: usize = std::str::from_utf8(&head[from..end])
            .ok()?
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || !(c.is_ascii() || c.is_whitespace()))
            .map(char::len_utf8)
            .sum();
        if len == 0 {
            let complete =
                head[from..end].last().is_none_or(|c| matches!(c, b'=' | b'(' | b'[' | b'{' | b'}' | b',' | b';' | b'!' | b'&' | b'|' | b'+' | b'-'));
            return name.map(|name| CalleePath { name, parts, method: false, complete });
        }
        let start = end - len;
        name.get_or_insert(start);
        parts.push(&head[start..end]);
        let before = &head[from..trim_end(from, start)?];
        if before.ends_with(b"::") {
            to = from + before.len() - 2;
        } else {
            return name.map(|name| CalleePath { name, parts, method: before.ends_with(b"."), complete: true });
        }
    }
}

/// Whether the source of the `for … in <source>` head `head` yields at least one item, for an
/// integer range with literal bounds (`0..3` and `0..=0` do, `0..0` and `5..=4` do not) or an array
/// literal (`[a, b]` and `[x; 2]` do, `[]` and `[x; 0]` do not). `None` for any other source.
fn literal_source_yields(head: &[u8]) -> Option<bool> {
    let &kw = words(head, b"in", 3, head.len()).first()?;
    let mut source: String = String::from_utf8_lossy(&head[kw + 2..]).chars().filter(|c| !c.is_whitespace()).collect();
    // A borrowed array literal (`&[a, b]`, `&mut [x; 0]`) yields as many items as the array.
    loop {
        if let Some(rest) = source.strip_prefix('&') {
            source = rest.strip_prefix("mut").filter(|r| r.starts_with(['[', '('])).unwrap_or(rest).to_owned();
        } else if source.starts_with('(') && matching(source.as_bytes(), 0) == Some(source.len() - 1) {
            source = source[1..source.len() - 1].to_owned();
        } else {
            break;
        }
    }
    if source.starts_with('[') && matching(source.as_bytes(), 0) == Some(source.len() - 1) {
        let items = &source[1..source.len() - 1];
        return match top_level_at(items, ";").first() {
            Some(&semi) => integer_literal(&items[semi + 1..]).map(|n| n > 0),
            None => Some(!items.is_empty()),
        };
    }
    if let Some((low, high)) = source.split_once("..=") {
        return integer_literal(low).zip(integer_literal(high)).map(|(low, high)| low <= high);
    }
    let (low, high) = source.split_once("..")?;
    integer_literal(low).zip(integer_literal(high)).map(|(low, high)| low < high)
}

/// Where the name of a call whose `(` is at `open` ends: right before the `(`, or before the
/// `::<…>` of a turbofish (`app.run::<Mode>(c)`). `None` when no name precedes the `(`.
fn call_name_end(b: &[u8], from: usize, open: usize) -> Option<usize> {
    // Masked comments leave spaces between the name and the `(` (`app.run /* note */ (c)`).
    let before = from + b[from..open].trim_ascii_end().len();
    if before > from && is_ident(b[before - 1]) {
        // A keyword before a parenthesized expression (`if (a)`, `return (x)`) is not a call.
        let mut start = before;
        while start > from && is_ident(b[start - 1]) {
            start -= 1;
        }
        const KEYWORDS: [&[u8]; 15] =
            [b"if", b"else", b"match", b"while", b"for", b"in", b"return", b"break", b"let", b"mut", b"move", b"async", b"await", b"as", b"loop"];
        let keyword = KEYWORDS.contains(&&b[start..before]);
        return (before == open || !keyword).then_some(before);
    }
    if before == from || b[before - 1] != b'>' {
        return None;
    }
    let mut depth = 0usize;
    for i in (from..before).rev() {
        match b[i] {
            b'>' if i == 0 || b[i - 1] != b'-' => depth += 1,
            b'<' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let head = b[from..i].trim_ascii_end();
                    let end = head.strip_suffix(b"::")?.trim_ascii_end().len();
                    return (end > 0 && is_ident(b[from + end - 1])).then_some(from + end);
                }
            }
            b';' | b'{' | b'}' => return None,
            _ => {}
        }
    }
    None
}

/// Whether a call starting at `start` in the loop body `b[from..to]` runs whenever the loop's
/// assertions pass. A call after `||` in its statement may not run (`menu(c).is_some() || app.run(c)`,
/// also with a block as the right operand); the right side of `&&` has to run only in an asserted
/// condition. A call inside a closure bound with `let` runs only when the loop calls
/// that closure ([`closure_calls`]), and a call in a closure that is not bound does not count. A call
/// in a nested `for` body counts only when the loop's source yields an item ([`literal_source_yields`]).
fn runs_with_assertion(b: &[u8], from: usize, to: usize, start: usize) -> bool {
    runs_with_assertion_within(b, from, to, start, &[], false)
}

/// Whether `at` lies in the arguments of a `stringify!` in `b[from..to]`, which are not evaluated.
fn in_stringify(b: &[u8], from: usize, to: usize, at: usize) -> bool {
    stringify_args(b, from, to).iter().any(|&(open, close)| open < at && at < close)
}

/// The brackets around the arguments of each `stringify!` in `b[from..to]`.
fn stringify_args(b: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    calls_at(b, from, to).into_iter().filter(|(_, name, _)| name == "stringify!").filter_map(|(p, _, _)| macro_args(b, p)).collect()
}

/// The brackets around the arguments of the macro whose name starts at `name` (`stringify!(…)`,
/// also with whitespace before or after the `!`).
fn macro_args(b: &[u8], name: usize) -> Option<(usize, usize)> {
    let end = name + b[name..].iter().take_while(|&&c| is_ident(c)).count();
    let bang = skip_ws(b, end);
    let open = (b.get(bang) == Some(&b'!')).then(|| skip_ws(b, bang + 1))?;
    matching(b, open).map(|close| (open, close))
}

/// Checks whether `start` runs whenever assertions pass, or may run at all when `may_run` is true.
/// `active` holds positions being checked so recursive closure calls terminate.
fn runs_with_assertion_within(b: &[u8], from: usize, to: usize, start: usize, active: &[usize], may_run: bool) -> bool {
    if active.contains(&start) || may_run && in_sibling_arm(b, from, start, to) {
        return false;
    }
    let mut active = active.to_vec();
    active.push(start);
    if in_stringify(b, from, to, start) || in_uncalled_closure(b, from, to, start, &active, may_run) {
        return false;
    }
    // Check enclosing blocks independently of the call's statement: an earlier semicolon inside
    // a conditional block does not make its later statements run unconditionally.
    for open in (from..start).filter(|&i| b[i] == b'{' && matching(b, i).is_some_and(|close| start < close)) {
        let mut head = open;
        while head > from {
            head -= 1;
            match b[head] {
                b')' | b']' => {
                    let Some(back) = (from..head).rev().find(|&i| matching(b, i) == Some(head)) else { return false };
                    head = back;
                }
                b';' | b'{' | b'}' => {
                    head += 1;
                    break;
                }
                _ => {}
            }
        }
        let prefix_at = skip_ws(b, head).min(open);
        let prefix = b[head..open].trim_ascii();
        // A loop label (`'outer: for …`, `'été: for …`) comes before the keyword.
        let labeled = prefix
            .strip_prefix(b"'")
            .map(|rest| rest.split_at(rest.iter().take_while(|&&c| is_ident(c) || !c.is_ascii()).count()))
            .and_then(|(label, rest)| {
                rest.trim_ascii_start()
                    .strip_prefix(b":")
                    .filter(|r| !label.is_empty() && r.first() != Some(&b':'))
                    .map(|r| (label, r.trim_ascii_start()))
            });
        let label = labeled.map(|(label, _)| label);
        let prefix = labeled.map_or(prefix, |(_, rest)| rest);
        let nested_for = prefix.starts_with(b"for") && prefix.get(3).is_some_and(u8::is_ascii_whitespace);
        // Where the `async` of an async block starts, with any whitespace before `move`.
        let async_kw = async_block_keyword(b, prefix_at, open).map(|(kw, _)| kw);
        // A closure body, an async block or a nested `for` body can be left before the call
        // (`block_on(async { if skip { return; } app.run(c); })`) while the loop's assertions still run.
        // When `may_run` asks whether the call can run at all, only an exit that always runs first
        // (`|| { return; input = fallback(); }`) rules it out.
        let left_early = (async_kw.is_some() || nested_for || closure_params_head(prefix)) && exits_before(b, open, start, nested_for, may_run);
        if prefix.ends_with(b"||") || prefix.ends_with(b"&&") {
            if left_early || !runs_with_assertion_within(b, from, to, open, &active, may_run) {
                return false;
            }
        } else if nested_for
            && (left_early || !literal_source_yields(prefix).unwrap_or(may_run) || (!may_run && skips_rest_of_iteration(b, open, start, label)))
        {
            // A nested `for` body runs only when its source yields an item, and its later statements
            // only when no earlier `continue` skips them.
            return false;
        } else if let Some(kw) = async_kw {
            // An async block needs polling by await or block_on. Possible execution also follows stored futures.
            let polled = polled_in_place(b, from, kw, open)
                || may_run
                    && matching(b, open).is_some_and(|close| {
                        to <= close
                            || future_uses(b, from, to, kw, close + 1, 0)
                                .into_iter()
                                .any(|site| runs_with_assertion_within(b, from, to, site.at, &active, true))
                    });
            if !polled || left_early || !runs_with_assertion_within(b, from, to, kw, &active, may_run) {
                return false;
            }
        } else if left_early
            // A block behind a literal `false` guard (`if false { reset(); }`) never runs.
            || (may_run && never_runs_guard(prefix))
            || (!may_run
                && !prefix.ends_with(b"|")
                && !nested_for
                && (prefix.ends_with(b"=>")
                    || [b"if".as_slice(), b"else", b"match", b"while"].iter().any(|kw| !words(prefix, kw, 0, prefix.len()).is_empty())
                    || (!words(prefix, b"loop", 0, prefix.len()).is_empty()
                        && matching(b, open).is_some_and(|close| !words(b, b"break", open + 1, close).is_empty()))))
        {
            // A nested `for` body whose source yields an item runs, like the loop body itself;
            // [`feeds_entry`] keeps its own bindings apart.
            return false;
        }
    }
    // The statement starts after a `;` or an unmatched brace, except for the `{` of a block that is
    // the operand of `||` or `&&`.
    let mut stmt = from;
    let mut braces = 0usize;
    // The outermost parenthesis or bracket that encloses the call inside its innermost block: a block
    // after it is an earlier argument or element (`accept({ 0 }, app.run(c))`, also
    // `accept({ 0 }, wrap(app.run(c)))`), not an earlier statement.
    let encloses = |i: usize| matching(b, i).is_none_or(|close| start < close);
    let block = (from..start).rev().find(|&i| b[i] == b'{' && encloses(i));
    let group = (block.map_or(from, |open| open + 1)..start).find(|&i| matches!(b[i], b'(' | b'[') && encloses(i));
    for i in (from..start).rev() {
        match b[i] {
            b'}' if braces == 0 && group.is_some_and(|g| g < i) => braces += 1,
            // A block that ends before the call closes an earlier statement (`if a || b {} app.run(c)`)
            // unless an operator joins the call's expression to it.
            b'}' if braces == 0 && {
                let after = b[i + 1..start].trim_ascii_start();
                !(after.starts_with(b"||") || after.starts_with(b"&&") || after.starts_with(b".") || after.starts_with(b"?"))
            } =>
            {
                stmt = i + 1;
                break;
            }
            b'}' => braces += 1,
            b'{' if braces > 0 => braces -= 1,
            b'{' => {
                let before = b[from..i].trim_ascii_end();
                if !(before.ends_with(b"||") || before.ends_with(b"&&")) {
                    stmt = i + 1;
                    break;
                }
            }
            b';' if braces == 0 => {
                stmt = i + 1;
                break;
            }
            _ => {}
        }
    }
    // Only an operator at the call's own nesting level or an enclosing one counts, not one inside
    // an earlier group (`(a || b) && app.run(c)`). A logical OR follows an operand;
    // otherwise the pipes open a zero-argument closure, optionally preceded by `move` or `async`.
    // Earlier sibling elements cannot skip the call, but guards around their group still can.
    let mut depth = 0usize;
    // The parameter lists of closures with parameters (`let run = |c: Command| …`,
    // `Some(|_: ()| …)`): a `|` where an expression starts, up to the next `|`.
    let params: Vec<(usize, usize)> = (stmt..start)
        .filter(|&pipe| b[pipe] == b'|' && b.get(pipe + 1) != Some(&b'|') && pipe.checked_sub(1).is_none_or(|p| b[p] != b'|'))
        .filter(|&pipe| {
            let head = String::from_utf8_lossy(b[stmt..pipe].trim_ascii());
            let head = strip_closure_keywords(&head).0.as_bytes();
            head.is_empty()
                || matches!(head.last(), Some(b'(' | b'[' | b'{' | b','))
                || head.ends_with(b"=") && !matches!(head.get(head.len().wrapping_sub(2)), Some(b'=' | b'!' | b'<' | b'>'))
        })
        .filter_map(|pipe| closure_params_end(b, pipe, start).map(|end| (pipe, end)))
        .collect();
    let mut closure = None;
    let mut sibling = false;
    // Set after an `||` that may run the call: every `&&` further left belongs to its left operand
    // (`false && ready || reset()`), so it does not guard the call, until an enclosing group opens.
    let mut alternative = false;
    for i in (stmt + 1..start).rev() {
        if let Some(&(pipe, _)) = params.iter().find(|&&(pipe, end)| pipe <= i && i <= end) {
            // A closure that encloses the call at its own level, not a sibling element.
            if i == pipe && depth == 0 && !sibling {
                closure = Some(pipe);
            }
            continue;
        }
        match b[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth == 0 => {
                sibling = false;
                alternative = false;
            }
            b'(' | b'[' | b'{' => depth -= 1,
            _ => {}
        }
        if depth != 0 {
            continue;
        }
        if b[i] == b',' {
            sibling = true;
        }
        if sibling {
            continue;
        }
        if b[i] == b'=' && !matches!(b.get(i + 1), Some(b'=' | b'>')) && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>') {
            break;
        }
        if b[i] == b'&'
            && b[i - 1] == b'&'
            && !alternative
            && ((!may_run
                && b[stmt..i - 1].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'"' | b'\'' | b'?' | b'}'))
                && !asserted_conjunction(b, from, to, i - 1))
                || (may_run && literal_operand(b, stmt, i - 1, b"false")))
        {
            return false;
        }
        if b[i] == b'|' && b[i - 1] == b'|' {
            let end = (stmt..i - 1).rev().find(|&j| !b[j].is_ascii_whitespace()).map_or(stmt, |j| j + 1);
            let prefix = &b[stmt..end];
            let moved = prefix.ends_with(b"move") && (prefix.len() == 4 || !is_ident(prefix[prefix.len() - 5]));
            let asynchronous = prefix.ends_with(b"async") && (prefix.len() == 5 || !is_ident(prefix[prefix.len() - 6]));
            if !moved
                && !asynchronous
                && prefix.last().is_some_and(|&c| is_ident(c) || c.is_ascii_digit() || matches!(c, b')' | b']' | b'"' | b'\'' | b'?' | b'}'))
            {
                // A literal `true` always skips the right side; any other operand may let it run.
                if may_run && !literal_operand(b, stmt, i - 1, b"true") {
                    alternative = true;
                    continue;
                }
                return false;
            }
            closure = Some(stmt + prefix.len());
        }
    }
    // `let run = || app.run(c);`: the closure's body runs only where the loop calls `run`. A closure
    // that is not bound with `let` (`Some(|| app.run(c))`) shows no call of it.
    let Some(end) = closure else { return true };
    let head = String::from_utf8_lossy(&b[stmt..end]);
    let (bare, asynchronous) = strip_closure_keywords(head.trim_end());
    // Unwrap parentheses whose outer closing parenthesis ends the initializer.
    let unwrapped = parenthesized_closure_binding_head(b, stmt, start, bare);
    let binding_head = unwrapped.unwrap_or(bare);
    let Some(binding) = binding_head.trim_start().strip_suffix('=').and_then(|h| h.strip_prefix("let")).filter(|h| opens_let_pattern(h)) else {
        // Other callees may invoke or retain a callback, but an unused constructor only stores it.
        let discarded = bare.ends_with('(') && (stmt + bare.len()).checked_sub(1).is_some_and(|open| discarding_call_at(b, open));
        let may_call = may_run
            && !discarded
            && closure_body_end(b, end, to).is_some_and(|close| !stored_closure(b, from, stmt + bare.len(), close, to, &active, asynchronous));
        // `(|| app.run(c))()` calls the closure where it is written.
        let open = stmt + bare.len();
        let Some(close) = open.checked_sub(1).filter(|&o| b[o] == b'(').and_then(|o| matching(b, o)) else { return may_call };
        let call = skip_ws(b, close + 1);
        if b.get(call) != Some(&b'(') {
            return may_call;
        }
        // An async closure's future runs when it is passed straight to `block_on` or awaited. A `|`
        // before `block_on` may open a closure around it (`let _saved = || block_on(…);`) that
        // never runs. Grouping parentheses around the call (`block_on(((async || …)()))`) are skipped.
        let before = |end: usize| (stmt..end).rev().find(|&i| !b[i].is_ascii_whitespace());
        let blocked = matching(b, call).is_some_and(|mut inner| {
            let mut outer = before(open.saturating_sub(1));
            loop {
                let Some((o, c)) = outer.filter(|&o| b[o] == b'(' && !b[stmt..o].contains(&b'|')).and_then(|o| matching(b, o).map(|c| (o, c))) else {
                    break false;
                };
                let rest = b[inner + 1..c].trim_ascii();
                if ends_with_block_on(&b[..o]) {
                    break matches!(rest, b"" | b",");
                }
                if !rest.is_empty() {
                    break false;
                }
                inner = c;
                outer = before(o);
            }
        });
        if !asynchronous || blocked {
            return true;
        }
        let next = matching(b, call).map_or(b.len(), |c| skip_ws(b, c + 1));
        return b[next..].starts_with(b".await") && !b.get(next + 6).copied().is_some_and(is_ident);
    };
    let Some(name) = pattern_names(binding).last() else { return false };
    if may_run {
        return callback_use_sites(b, &name, skip_ws(b, stmt), end, to, asynchronous, 0)
            .into_iter()
            .any(|site| runs_with_assertion_within(b, from, to, site.at, &active, true));
    }
    closure_calls(b, &name, skip_ws(b, stmt), end, to, asynchronous)
        .into_iter()
        .any(|at| runs_with_assertion_within(b, from, to, at, &active, may_run))
}

/// Finds the last non-whitespace byte of the closure body after the parameters opened at `pipe`.
fn closure_body_end(b: &[u8], pipe: usize, to: usize) -> Option<usize> {
    let body = skip_ws(b, closure_params_end(b, pipe, to)? + 1);
    let mut after = body;
    while after < to && !matches!(b[after], b',' | b';' | b')' | b']' | b'}') {
        let next = skip_turbofish(b, after);
        after = if next != after {
            next
        } else if matches!(b[after], b'(' | b'[' | b'{') {
            matching(b, after).unwrap_or(to) + 1
        } else {
            after + 1
        };
    }
    let close = body + b[body..after.min(to)].trim_ascii_end().len();
    (close > body).then(|| close - 1)
}

/// The head before parentheses around a closure initializer, when each pair encloses `start`
/// and the outer closing parenthesis ends the statement.
fn parenthesized_closure_binding_head<'a>(b: &[u8], stmt: usize, start: usize, mut head: &'a str) -> Option<&'a str> {
    let mut inner_close = None;
    while let Some(prefix) = head.strip_suffix('(') {
        let close = matching(b, stmt + prefix.len())?;
        if close < start || inner_close.is_some_and(|inner| !b[inner + 1..close].trim_ascii().is_empty()) {
            return None;
        }
        inner_close = Some(close);
        head = prefix.trim_end();
    }
    inner_close.filter(|&close| b.get(skip_ws(b, close + 1)) == Some(&b';')).map(|_| head)
}

/// The `|` that closes the closure parameter list opened by the `|` at `pipe`, before `to`, when the
/// text between them can be a parameter list. Parameters may carry types (`|c: Command|`,
/// `|p: &[u8; 4]|`, `|f: fn() -> bool|`) and struct patterns (`|Row { c, .. }|`), but not a block,
/// a string, a method call or an assignment.
fn closure_params_end(b: &[u8], pipe: usize, to: usize) -> Option<usize> {
    let mut i = pipe + 1;
    loop {
        match b[..to].get(i)? {
            b'|' => break Some(i),
            b'"' | b'.' | b'=' | b'}' => break None,
            b'{' => {
                // A struct pattern follows its path (`Row {`); its braces hold names, labels and `..`.
                let named = b[pipe + 1..i].trim_ascii_end().last().copied().is_some_and(is_ident);
                let close = matching(b, i).filter(|&c| c < to && named)?;
                if !struct_pattern_braces(b, i, close) {
                    break None;
                }
                i = close + 1;
            }
            _ => i += 1,
        }
    }
}

/// Where the body of the closure whose parameter list closes with the `|` at `end` starts. An
/// explicit return type comes before a block body (`|c: Command| -> Result<(), Error> { … }`).
fn closure_body_start(b: &[u8], end: usize, to: usize) -> usize {
    let body = skip_ws(b, end + 1);
    if !b[body..to.max(body)].starts_with(b"->") {
        return body;
    }
    // Brackets in the return type (`-> [u8; { 1 }]`) hold no body.
    let mut i = body + 2;
    while i < to && b[i] != b'{' {
        i = if matches!(b[i], b'(' | b'[') { matching(b, i).map_or(to, |close| close + 1) } else { i + 1 };
    }
    i.min(to)
}

/// Whether the braces of the struct pattern opening at `open` and closing at `close` hold only names,
/// labels, `..` and nested struct patterns (`Outer { row: Row { c } }`).
fn struct_pattern_braces(b: &[u8], open: usize, close: usize) -> bool {
    let mut i = open + 1;
    while i < close {
        match b[i] {
            b'"' | b'=' | b';' | b'}' => return false,
            b'{' => {
                let named = b[open + 1..i].trim_ascii_end().last().copied().is_some_and(is_ident);
                match matching(b, i).filter(|&c| c < close && named) {
                    Some(c) if struct_pattern_braces(b, i, c) => i = c + 1,
                    _ => return false,
                }
            }
            _ => i += 1,
        }
    }
    true
}

/// The patterns of a closure parameter list `params` without their types: the text of each
/// top-level parameter before its `:` (`c` in `c: Command`, `Row { c: other }` in `Row { c: other }: Row`).
fn closure_param_patterns(params: &str) -> Vec<&str> {
    let b = params.as_bytes();
    let (mut out, mut depth, mut start, mut typed) = (vec![], 0usize, 0, false);
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' | b'>' => depth = depth.saturating_sub(1),
            b':' if depth == 0 && !typed && b.get(i + 1) != Some(&b':') && (i == 0 || b[i - 1] != b':') => {
                out.push(&params[start..i]);
                typed = true;
            }
            b',' if depth == 0 => {
                if !typed {
                    out.push(&params[start..i]);
                }
                (start, typed) = (i + 1, false);
            }
            _ => {}
        }
    }
    if !typed {
        out.push(&params[start..]);
    }
    out
}

/// Whether a `continue` in the loop body that opens at `open` comes before `start` and skips the
/// rest of that loop's iteration: one with the loop's `label`, or one without a label that is not
/// inside a nested `for`, `while` or `loop` body. A labeled `continue` inside a nested loop with the
/// same label targets that nested loop. Only a `continue` that starts an expression counts, not one
/// inside the tokens of a macro that does not run them (`stringify!(continue)`) or a raw identifier
/// (`r#continue`). A `continue` inside a nested `for` over a literal source that yields nothing
/// (`for _ in 0..0`) never runs and does not count. A `continue` at the start of the body counts. A `break` in
/// the body already rules out a census hit, so only `continue` is read here.
fn skips_rest_of_iteration(b: &[u8], open: usize, start: usize, label: Option<&[u8]>) -> bool {
    let label_at = |at: usize| {
        let name = &b[at..];
        &name[..name.iter().take_while(|&&c| is_ident(c) || !c.is_ascii()).count()]
    };
    // The labels of the nested loops whose bodies hold `at` (`None` for a loop without a label), each
    // with whether the loop is a `for` over a literal source that yields nothing (`0..0`), so that
    // its body never runs.
    let nested_loops = |at: usize| -> Vec<(Option<&[u8]>, bool)> {
        (open + 1..at)
            .filter(|&k| b[k] == b'{' && matching(b, k).is_some_and(|close| at < close))
            .filter_map(|k| {
                // Groups in the head (`for _ in (0..2).filter(|_| { true })`) are skipped whole.
                let mut head_start = k;
                while head_start > open + 1 {
                    head_start -= 1;
                    match b[head_start] {
                        b')' | b']' => head_start = (open + 1..head_start).rev().find(|&i| matching(b, i) == Some(head_start))?,
                        b';' | b'{' | b'}' => {
                            head_start += 1;
                            break;
                        }
                        _ => {}
                    }
                }
                let mut lead = k - b[head_start..k].trim_ascii_start().len();
                let loop_kw =
                    |head: &[u8]| [b"for".as_slice(), b"while", b"loop"].into_iter().find(|kw| words(head, kw, 0, head.len()).first() == Some(&0));
                // A loop used as an expression comes after an initializer or an operand (`let _ = for …`,
                // `x = 'inner: loop …`, `return while …`).
                if !b[lead..k].starts_with(b"'") && loop_kw(&b[lead..k]).is_none() {
                    let mut depth = 0i32;
                    let eq = (lead..k).find(|&i| {
                        match b[i] {
                            b'(' | b'[' => depth += 1,
                            b')' | b']' => depth -= 1,
                            _ => {}
                        }
                        depth == 0 && is_assignment(b, i)
                    });
                    if let Some(eq) = eq {
                        lead = skip_ws(b, eq + 1);
                    }
                    // Grouping parentheses (`let _ = (for … { … });`) also open before the keyword.
                    for w in [b"(".as_slice(), b"return", b"break", b"("] {
                        while lead < k && b[lead..].starts_with(w) && (w == b"(" || words(b, w, lead, k).first() == Some(&lead)) {
                            lead = skip_ws(b, lead + w.len());
                        }
                    }
                }
                let head = b[lead..k].trim_ascii_end();
                // A loop label (`'inner: for …`) comes before the keyword.
                let (inner, head) = match head.strip_prefix(b"'") {
                    Some(rest) => {
                        let name = label_at(lead + 1);
                        let after = rest[name.len()..].trim_ascii_start().strip_prefix(b":")?;
                        (Some(name), after.trim_ascii_start())
                    }
                    None => (None, head),
                };
                let kw = loop_kw(head)?;
                Some((inner, kw == b"for" && literal_source_yields(head) == Some(false)))
            })
            .collect()
    };
    // Whether `at` sits inside the tokens of a macro that does not run them (`stringify!({ continue; })`).
    // Other macros (`vec![{ continue; }]`) may run their arguments, so their `continue` still counts.
    let in_macro = |at: usize| {
        (open + 1..at).any(|k| {
            matches!(b[k], b'(' | b'[' | b'{')
                && matching(b, k).is_some_and(|close| at < close)
                && b[open + 1..k].trim_ascii_end().strip_suffix(b"!").map(<[u8]>::trim_ascii_end).is_some_and(|h| {
                    let name = &h[h.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1)..];
                    matches!(name, b"stringify" | b"concat_idents" | b"macro_rules")
                })
        })
    };
    words(b, b"continue", open + 1, start).into_iter().any(|at| {
        // The start of the loop body also starts an expression, and so do an assignment, an opening
        // parenthesis, a comma, and a `return` or `break` operand (`let _: () = continue;`).
        let before = b[open + 1..at].trim_ascii_end();
        let starts_expr = before.last().is_none_or(|&c| matches!(c, b'{' | b'}' | b';' | b'>' | b'(' | b','))
            || before.len().checked_sub(1).is_some_and(|i| is_assignment(before, i))
            || [b"return".as_slice(), b"break"]
                .iter()
                .any(|w| before.ends_with(w) && !before.len().checked_sub(w.len() + 1).is_some_and(|i| is_ident(before[i])));
        if !starts_expr || in_macro(at) {
            return false;
        }
        let nested = nested_loops(at);
        let quote = skip_ws(b, at + b"continue".len());
        if b.get(quote) == Some(&b'\'') {
            let name = label_at(quote + 1);
            // A `continue` inside a nested loop whose body never runs never executes.
            label == Some(name) && !nested.iter().any(|&(inner, never_runs)| never_runs || inner == Some(name))
        } else {
            nested.is_empty()
        }
    })
}

/// The head before a closure's parameters with a trailing `move` and `async` removed, and whether
/// the closure is async.
fn strip_closure_keywords(head: &str) -> (&str, bool) {
    fn keyword<'a>(h: &'a str, kw: &str) -> Option<&'a str> {
        h.strip_suffix(kw).filter(|rest| !rest.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')).map(str::trim_end)
    }
    let head = head.trim_end();
    let head = keyword(head, "move").unwrap_or(head);
    match keyword(head, "async") {
        Some(head) => (head, true),
        None => (head, false),
    }
}

/// The function returns call offsets in `b[after..to]` for the closure that the `let` at `bound`
/// binds to `name`. It accepts `name(…)` and grouped or borrowed callees. A method (`other.run()`)
/// or a path (`other::run()`) does not name that closure. Calls after the end of the binding's
/// block or under a later in-scope binding of the same name do not count. An async closure call
/// counts only when its result is awaited (`run().await`) or passed directly to `block_on`.
fn closure_calls(b: &[u8], name: &str, bound: usize, after: usize, to: usize, asynchronous: bool) -> Vec<usize> {
    closure_mentions(b, name, bound, after, to)
        .into_iter()
        .filter(|&at| {
            let Some((call, end)) = callback_call(b, at, name) else { return false };
            !asynchronous || !polled_expression(b, bound, call, end).is_empty()
        })
        .collect()
}

fn callback_call(b: &[u8], at: usize, name: &str) -> Option<(usize, usize)> {
    let (mut call, mut end) = (at, at + name.len());
    while let Some(group) = enclosing_open(b, call).filter(|&open| b[open] == b'(') {
        let before = b[..group].trim_ascii_end();
        let close = skip_ws(b, end);
        if matching(b, group) != Some(close)
            || !callback_alias(&b[group + 1..close], name.as_bytes(), 0)
            || before.last().copied().is_some_and(|c| is_ident(c) || matches!(c, b')' | b']' | b'>'))
        {
            break;
        }
        call = group;
        end = close + 1;
    }
    let open = skip_ws(b, end);
    (b.get(open) == Some(&b'(')).then(|| matching(b, open)).flatten().map(|close| (call, close + 1))
}

fn closure_mentions(b: &[u8], name: &str, bound: usize, after: usize, to: usize) -> Vec<usize> {
    let to = to.min(block_close(b, bound));
    let rebinds = |l: usize, at: usize| {
        let end = statement_end(&b[..to], l).min(to);
        let eq = (l + 3..end).find(|&i| b[i] == b'=' && !matches!(b.get(i + 1), Some(b'=' | b'>')) && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>'));
        // The new name is in scope from the end of its statement (`let run = run();` still calls the
        // earlier closure) to the end of its block.
        block_close(b, l) > at
            && eq.is_some_and(|eq| {
                (at < eq || statement_end(&b[..to], eq) < at) && pattern_names(&String::from_utf8_lossy(&b[l + 3..eq])).any(|n| n == name)
            })
    };
    words(b, name.as_bytes(), after, to)
        .into_iter()
        .filter(|&at| {
            // A method (`other.run()`) or a path (`other::run()`) names something else.
            let before = b[..at].trim_ascii_end();
            if before.last() == Some(&b'.') || before.ends_with(b"::") || b.get(skip_ws(b, at + name.len())) == Some(&b':') {
                return false;
            }
            let pattern = for_binding(b, name, at).max(closure_binding(b, name, at)).max(arm_binding(b, name, at));
            !(pattern.is_some_and(|p| p > bound) || words(b, b"let", bound + 3, at).into_iter().any(|l| rebinds(l, at)))
        })
        .collect()
}

#[cfg(test)]
std::thread_local! {
    static CALLBACK_USE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn callback_uses(b: &[u8], name: &str, bound: usize, after: usize, to: usize, asynchronous: bool, depth: usize) -> Vec<usize> {
    callback_use_sites(b, name, bound, after, to, asynchronous, depth).into_iter().map(|site| site.at).collect()
}

#[derive(Clone)]
struct CallbackUse {
    at: usize,
    gates: Vec<usize>,
}

struct CallbackUses<'a> {
    b: &'a [u8],
    to: usize,
    asynchronous: bool,
    expanded: HashSet<(usize, String)>,
}

fn callback_use_sites(b: &[u8], name: &str, bound: usize, after: usize, to: usize, asynchronous: bool, depth: usize) -> Vec<CallbackUse> {
    CallbackUses { b, to, asynchronous, expanded: HashSet::new() }.collect(name, bound, after, depth)
}

impl CallbackUses<'_> {
    fn collect(&mut self, name: &str, bound: usize, after: usize, depth: usize) -> Vec<CallbackUse> {
        #[cfg(test)]
        CALLBACK_USE_VISITS.with(|visits| visits.set(visits.get().saturating_add(1)));
        let b = self.b;
        let to = self.to;
        let mut uses: Vec<_> =
            closure_calls(b, name, bound, after, to, self.asynchronous).into_iter().map(|at| CallbackUse { at, gates: vec![at] }).collect();
        for at in closure_mentions(b, name, bound, after, to) {
            let discarded = (bound..at).filter(|&open| b[open] == b'(').any(|open| {
                matching(b, open)
                    .is_some_and(|close| at < close && discarding_call_at(b, open) && callback_alias(&b[open + 1..close], name.as_bytes(), 0))
            });
            if discarded {
                continue;
            }
            if let Some((call, end)) = callback_call(b, at, name) {
                if self.asynchronous && depth < 32 {
                    uses.extend(future_uses(b, bound, to, call, end, depth + 1));
                }
                continue;
            }
            if self.asynchronous {
                let polled = polled_expression(b, bound, at, at + name.len());
                if !polled.is_empty() {
                    uses.extend(polled);
                    continue;
                }
            }
            let alias = words(b, b"let", bound + 3, at).into_iter().rev().find_map(|decl| {
                let end = statement_end(&b[..to], decl).min(to);
                let eq = let_pattern_end(b, decl + 3).min(end);
                (eq < at && at < end && callback_alias(&b[eq + 1..end], name.as_bytes(), 0)).then_some((decl, eq, end))
            });
            if let Some((decl, eq, end)) = alias.filter(|_| depth < 32) {
                for (alias, (from, until)) in callback_bindings(b, &b[decl + 3..annotation_start(b, decl + 3, eq)], eq + 1, end, 0) {
                    if callback_alias(&b[from..until], name.as_bytes(), 0) && self.expanded.insert((decl, alias.clone())) {
                        let mut inherited = self.collect(&alias, decl, end + 1, depth + 1);
                        for site in &mut inherited {
                            site.gates.extend([decl, at]);
                        }
                        uses.extend(inherited);
                    }
                }
            } else {
                let mut gates = consumer_gates(b, at);
                gates.push(at);
                uses.push(CallbackUse { at, gates });
            }
        }
        uses
    }
}

fn future_uses(b: &[u8], from: usize, to: usize, start: usize, end: usize, depth: usize) -> Vec<CallbackUse> {
    if depth > 32 {
        return vec![CallbackUse { at: start, gates: vec![start] }];
    }
    let direct = polled_expression(b, from, start, end);
    if !direct.is_empty() {
        return direct;
    }
    let future = &b[start..end];
    if (from..start)
        .filter(|&at| b[at] == b'(')
        .any(|at| matching(b, at).is_some_and(|close| end <= close && discarding_call_at(b, at) && callback_alias(&b[at + 1..close], future, 0)))
    {
        return vec![];
    }
    if let Some((decl, eq, until)) = words(b, b"let", from, start).into_iter().rev().find_map(|decl| {
        let eq = let_pattern_end(b, decl + 3);
        let until = statement_end(b, decl).min(to);
        (eq < start && end <= until && callback_alias(&b[eq + 1..until], future, 0)).then_some((decl, eq, until))
    }) {
        return callback_bindings(b, &b[decl + 3..annotation_start(b, decl + 3, eq)], eq + 1, until, 0)
            .into_iter()
            .filter(|(_, (first, last))| callback_alias(&b[*first..*last], future, 0))
            .flat_map(|(name, _)| {
                let mut uses = callback_use_sites(b, &name, decl, until + 1, to, true, depth + 1);
                for site in &mut uses {
                    site.gates.extend([decl, start]);
                }
                uses
            })
            .collect();
    }
    let statement = b[from..start].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(from, |at| from + at + 1);
    let until = statement_end(b, statement).min(to);
    if end <= until && callback_alias(&b[statement..until], future, 0) { vec![] } else { vec![CallbackUse { at: start, gates: vec![start] }] }
}

fn polled_expression(b: &[u8], from: usize, mut start: usize, mut end: usize) -> Vec<CallbackUse> {
    let original = start;
    let mut before = from + b[from..start].trim_ascii_end().len();
    // Unwrap parentheses around the block, but not the parentheses of a call (`wrap(async { … })`).
    while before > from
        && b[before - 1] == b'('
        && !b[from..before - 1].trim_ascii_end().last().copied().is_some_and(|c| is_ident(c) || matches!(c, b')' | b']' | b'>'))
    {
        let Some(close) = matching(b, before - 1).filter(|&close| close >= end && b[end..close].trim_ascii().is_empty()) else { break };
        start = before - 1;
        end = close + 1;
        before = from + b[from..start].trim_ascii_end().len();
    }
    let next = skip_ws(b, end);
    if awaits_at(b, next) {
        vec![CallbackUse { at: next, gates: vec![original, next] }]
    } else if let Some(callee) = block_on_callee(b, start, end) {
        vec![CallbackUse { at: callee, gates: vec![original, callee] }]
    } else {
        vec![]
    }
}

fn callback_bindings(b: &[u8], pattern: &[u8], from: usize, until: usize, depth: usize) -> Vec<(String, (usize, usize))> {
    let parts = tuple_elements(pattern, 0, pattern.len());
    let values = tuple_elements(b, from, until);
    if depth >= 32 || parts.is_empty() || values.is_empty() {
        return pattern_names(&String::from_utf8_lossy(pattern)).map(|name| (name, (from, until))).collect();
    }
    let arity = parts.len();
    let rest = parts.iter().position(|&(start, end)| pattern[start..end].trim_ascii() == b"..");
    let mut bindings = vec![];
    for (index, (start, end)) in parts.into_iter().enumerate() {
        let pattern = &pattern[start..end];
        if pattern.trim_ascii() == b".." {
            continue;
        }
        if let Some((from, until)) = (TupleBinding { index, arity, rest }).element(values.len()).and_then(|i| values.get(i).copied()) {
            bindings.extend(callback_bindings(b, pattern, from, until, depth + 1));
        } else {
            bindings.extend(pattern_names(&String::from_utf8_lossy(pattern)).map(|name| (name, (from, until))));
        }
    }
    bindings
}

fn callback_alias(expr: &[u8], name: &[u8], depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let expr = ungrouped(expr);
    if expr == name {
        return true;
    }
    let parts = split_args(expr, 0, expr.len());
    if parts.len() > 1 || expr.ends_with(b",") {
        return parts.iter().any(|&(from, to)| !words(expr, name, from, to).is_empty())
            && parts
                .into_iter()
                .filter(|&(from, to)| !words(expr, name, from, to).is_empty())
                .all(|(from, to)| callback_alias(&expr[from..to], name, depth + 1));
    }
    if let Some(inner) = expr.strip_prefix(b"[").and_then(|e| e.strip_suffix(b"]")) {
        return callback_alias(&inner[..statement_end(inner, 0)], name, depth + 1);
    }
    if let Some(rest) = expr.strip_prefix(b"&") {
        let rest = rest.trim_ascii_start();
        let rest = rest.strip_prefix(b"mut").filter(|r| r.first().is_some_and(u8::is_ascii_whitespace)).unwrap_or(rest);
        return callback_alias(rest, name, depth + 1);
    }
    let Some(open) = (0..expr.len()).rev().find(|&open| expr[open] == b'(' && matching(expr, open) == Some(expr.len() - 1)) else { return false };
    callee_path(&expr[..open]).is_some_and(|path| callback_carrier(&path))
        && callback_alias(
            expr[open + 1..expr.len() - 1].trim_ascii_end().strip_suffix(b",").unwrap_or(&expr[open + 1..expr.len() - 1]),
            name,
            depth + 1,
        )
}

fn callback_carrier(path: &CalleePath<'_>) -> bool {
    path.complete
        && !path.method
        && match path.parts.as_slice() {
            [name, ..] if matches!(*name, b"Some" | b"Ok" | b"Err") => true,
            [name, owner, ..] => *name == b"new" && matches!(*owner, b"Box" | b"Rc" | b"Arc"),
            _ => false,
        }
}

/// The function returns the callee offset when `b[start..end]` is the only argument of a `block_on` call
/// (`block_on(run())`, also `block_on (run())`, `executor::block_on(run())` or with a trailing
/// comma). A different function whose name ends in `block_on` does not match.
fn block_on_callee(b: &[u8], start: usize, end: usize) -> Option<usize> {
    let open = b[..start].trim_ascii_end().len().checked_sub(1).filter(|&o| b[o] == b'(')?;
    let path = callee_path(&b[..open])?;
    (path.parts.first().is_some_and(|name| *name == b"block_on")
        && matching(b, open).is_some_and(|close| close >= end && matches!(b[end..close].trim_ascii(), b"" | b",")))
    .then_some(path.name)
}

fn consumer_gates(b: &[u8], at: usize) -> Vec<usize> {
    let mut inside = at;
    let mut gates = vec![];
    while let Some(open) = enclosing_open(b, inside) {
        if b[open] == b'('
            && let Some(path) = callee_path(&b[..open])
        {
            gates.push(path.name);
        }
        inside = open;
    }
    gates
}

/// Whether an `&&` is at the top level of an assertion's first argument.
fn asserted_conjunction(b: &[u8], from: usize, to: usize, at: usize) -> bool {
    macro_calls(b, from, to).iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())).any(|a| {
        let Some(&(f, t)) = a.args.first() else { return false };
        required_conjunction(b, f, t, at, 0)
    })
}

/// Whether the `&&` at `at` has to hold for the condition `b[f..t]` to hold: it joins the
/// condition's top-level operands, or those of a parenthesized operand of a top-level `&&`
/// (`(a && b) && c`). An `||` at the same level lets the condition hold without it.
fn required_conjunction(b: &[u8], mut f: usize, mut t: usize, at: usize, depth: usize) -> bool {
    loop {
        f += b[f..t].len() - b[f..t].trim_ascii_start().len();
        t = f + b[f..t].trim_ascii_end().len();
        if b.get(f) != Some(&b'(') || matching(b, f) != t.checked_sub(1) {
            break;
        }
        f += 1;
        t -= 1;
    }
    let cond = String::from_utf8_lossy(&b[f..t]);
    if depth > 64 || at < f || t <= at || !top_level_at(&cond, "||").is_empty() {
        return false;
    }
    let ands = top_level_at(&cond, "&&");
    if ands.contains(&(at - f)) {
        return true;
    }
    // The operand that holds `at`, when it is a parenthesized group.
    let start = ands.iter().rev().map(|&a| f + a + 2).find(|&s| s <= at).unwrap_or(f);
    let end = ands.iter().map(|&a| f + a).find(|&e| e > at).unwrap_or(t);
    let open = skip_ws(b, start);
    let close = start + b[start..end].trim_ascii_end().len();
    b.get(open) == Some(&b'(') && matching(b, open) == close.checked_sub(1) && required_conjunction(b, open, close, at, depth + 1)
}

/// Whether `start` lies in the body of an `async` block that is not polled where it is written
/// ([`polled_in_place`]).
fn in_async_block(b: &[u8], from: usize, start: usize) -> bool {
    (from..start)
        .filter(|&i| b[i] == b'{' && matching(b, i).is_some_and(|close| start < close))
        .any(|open| async_block_keyword(b, from, open).is_some_and(|(kw, _)| !polled_in_place(b, from, kw, open)))
}

/// The close of the innermost `async move` block around `start` that captures `name`: a write to
/// `name` there changes the block's own copy, which ends with the block. A write to `name` that a
/// `let` in the block before `start` declares is a write to the block's own local, not to a capture.
fn async_move_copy_end(b: &[u8], from: usize, start: usize, name: &str) -> Option<usize> {
    (from..start)
        .rev()
        .filter(|&i| b[i] == b'{')
        .filter_map(|open| matching(b, open).filter(|&close| start < close).map(|close| (open, close)))
        .find(|&(open, _)| async_block_keyword(b, from, open).is_some_and(|(_, moved)| moved && !declared_in(b, open + 1, start, name)))
        .map(|(_, close)| close)
}

/// Whether `head`, the text of a statement before a `{`, ends with a closure's parameter list
/// (`let run = ||`, `move |c: Command|`), not with a logical OR (`ready ||`).
fn closure_params_head(head: &[u8]) -> bool {
    // A return type follows the parameters (`|| -> bool`, `|c: Command| -> Result<(), E>`).
    let head = match head.iter().rposition(|&c| c == b'|') {
        Some(p) if head[p + 1..].trim_ascii_start().starts_with(b"->") => &head[..=p],
        _ => head,
    };
    // A single closing pipe needs its opening pipe in a closure position: `0 | 1` in a match arm and
    // `a | b` are not parameter lists.
    let rest =
        head.strip_suffix(b"||").or_else(|| head.strip_suffix(b"|").and_then(|params| params.iter().rposition(|&c| c == b'|').map(|o| &params[..o])));
    rest.map(<[u8]>::trim_ascii_end).is_some_and(|rest| {
        rest.is_empty()
            || matches!(rest.last(), Some(b'=' | b'(' | b',' | b'{' | b';'))
            || rest.ends_with(b"=>")
            || [b"move".as_slice(), b"async"].iter().any(|kw| rest.strip_suffix(*kw).is_some_and(|h| !h.last().copied().is_some_and(is_ident)))
    })
}

/// Whether the block opening at `open` can be left before `start`: a closure body or async block by
/// a `return` or a `?`, and a loop body (`loop_body`) by a `break` or a `continue` (a `return` or `?`
/// there leaves the test, and the assertions with it). An exit inside a nested closure or async
/// block leaves only that one, and a `break` or `continue` inside a nested loop leaves only that loop.
/// A `return` whose operand holds `start` (`return app.run(c);`) runs the call first. With `definite`,
/// only an exit that always runs counts: a `return`, `break` or `continue` statement directly in the
/// block, not one in a nested block and not a `?`.
fn exits_before(b: &[u8], open: usize, start: usize, loop_body: bool, definite: bool) -> bool {
    // The innermost block in `b[open..]` that encloses `at`.
    let innermost = |at: usize| (open..at).rev().find(|&i| b[i] == b'{' && matching(b, i).is_some_and(|close| at < close)).unwrap_or(open);
    // Whether `b[from..to]` stays inside one expression: no `;` or `,` and no unmatched closing
    // bracket outside nested brackets.
    let one_expression = |from: usize, to: usize| {
        let mut depth = 0usize;
        b[from..to].iter().all(|&c| match c {
            b'(' | b'[' | b'{' => {
                depth += 1;
                true
            }
            b')' | b']' | b'}' => depth.checked_sub(1).map(|d| depth = d).is_some(),
            b';' | b',' => depth > 0,
            _ => true,
        })
    };
    // An expression-bodied closure (`|| return`, `|x| x?`) whose body holds `at`. The pipe at `p`
    // ends the parameter list, so the `||` of `skip || return` is read as a whole.
    let in_expression_closure = |at: usize| {
        let stmt = (open + 1..at).rev().find(|&i| matches!(b[i], b';' | b'{' | b'}')).map_or(open + 1, |i| i + 1);
        (stmt..at).any(|p| b[p] == b'|' && b[p + 1] != b'|' && closure_params_head(b[stmt..=p].trim_ascii()) && one_expression(p + 1, at))
    };
    let nested = |at: usize, loops: bool| {
        (!loops && in_expression_closure(at))
            || (open + 1..at).filter(|&i| b[i] == b'{' && matching(b, i).is_some_and(|close| at < close)).any(|inner| {
                let stmt = (open + 1..inner).rev().find(|&i| matches!(b[i], b';' | b'{' | b'}')).map_or(open + 1, |i| i + 1);
                let head = b[stmt..inner].trim_ascii();
                closure_params_head(head)
                    || async_block_keyword(b, stmt, inner).is_some()
                    || (loops
                        && [b"for".as_slice(), b"while", b"loop"]
                            .iter()
                            .any(|kw| head.starts_with(kw) && !head.get(kw.len()).copied().is_some_and(is_ident)))
            })
    };
    // A statement that starts at `at` directly in the block, and ends before `start`.
    let always = |at: usize| {
        innermost(at) == open
            && b[open + 1..at].trim_ascii_end().last().is_none_or(|c| matches!(c, b';' | b'{' | b'}'))
            && matching(b, open).is_some_and(|close| statement_end(&b[..close], at) < start)
    };
    // The arguments of `stringify!` are not evaluated.
    let unevaluated: Vec<(usize, usize)> =
        calls_at(b, open + 1, start).iter().filter(|(_, name, _)| name == "stringify!").filter_map(|&(p, _, _)| macro_args(b, p)).collect();
    let evaluated = |at: usize| !unevaluated.iter().any(|&(o, c)| o < at && at < c);
    // A raw identifier (`r#return`) names a binding, not the keyword.
    let keyword = |at: usize| !b[..at].ends_with(b"r#");
    let returns = words(b, b"return", open + 1, start)
        .into_iter()
        .any(|at| keyword(at) && evaluated(at) && !one_expression(at, start) && !nested(at, false) && (!definite || always(at)));
    // A `?` follows an operand: a name, a call or index, or a block expression (`{ prepare() }?`).
    let tries = !definite
        && (open + 2..start).any(|i| {
            b[i] == b'?'
                && evaluated(i)
                && (open + 1..i).rev().find(|&p| !b[p].is_ascii_whitespace()).is_some_and(|p| {
                    is_ident(b[p])
                        || matches!(b[p], b')' | b']')
                        // A block operand that is the body of an expression closure
                        // (`|| { … }?`) leaves only that closure.
                        || (b[p] == b'}'
                            && (open + 1..p)
                                .rev()
                                .find(|&o| b[o] == b'{' && matching(b, o) == Some(p))
                                .is_some_and(|o| !in_expression_closure(o)))
                })
                && !nested(i, false)
        });
    // Without `definite`, [`skips_rest_of_iteration`] reads a `continue`.
    let loops = loop_body
        && [b"break".as_slice(), b"continue"][..if definite { 2 } else { 1 }].iter().any(|kw| {
            words(b, kw, open + 1, start).into_iter().any(|at| keyword(at) && evaluated(at) && !nested(at, true) && (!definite || always(at)))
        });
    if loop_body { loops } else { returns || tries }
}

/// Whether a `let` in `b[body..start]` whose scope reaches `start` binds `name`.
fn declared_in(b: &[u8], body: usize, start: usize, name: &str) -> bool {
    words(b, b"let", body, start).into_iter().any(|l| {
        block_close(b, l) > start
            && (l + 3..start)
                .find(|&i| b[i] == b'=' && !matches!(b.get(i + 1), Some(b'=' | b'>')) && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>'))
                .is_some_and(|eq| pattern_names(&String::from_utf8_lossy(&b[l + 3..eq])).any(|n| n == name))
    })
}

/// Whether the left operand of the `&&` or `||` at `op` in the statement starting at `stmt` is the
/// literal `lit` (`false && …`, `true || …`), which decides the operator without its right side.
fn literal_operand(b: &[u8], stmt: usize, op: usize, lit: &[u8]) -> bool {
    let left = b[stmt..op].trim_ascii_end();
    // Parentheses around the literal group it (`(false) && …`); `(ready && true)` stays compound.
    let grouped = || {
        left.len()
            .checked_sub(1)
            .filter(|&close| left[close] == b')')
            .and_then(|close| (0..close).rev().find(|&o| left[o] == b'(' && matching(left, o) == Some(close)))
            .filter(|&open| ungrouped(&left[open..]) == lit)
            .map(|open| &left[..open])
    };
    left.strip_suffix(lit).or_else(grouped).filter(|rest| !rest.last().copied().is_some_and(is_ident)).is_some_and(|rest| {
        let rest = rest.trim_ascii_end();
        match rest.last() {
            None | Some(b'(' | b'{' | b',' | b';') => true,
            Some(b'=') => !matches!(rest.get(rest.len().wrapping_sub(2)), Some(b'=' | b'!' | b'<' | b'>')),
            // `a && true || …` has `a && true` as its left operand, while `a && false && …` is still false.
            Some(b'&') => lit == b"false" && rest.ends_with(b"&&"),
            Some(b'|') => rest.ends_with(b"||"),
            _ => false,
        }
    })
}

/// Whether `prefix`, the text of a statement before a block's `{`, is `if false`, `else if false` or
/// `while false`, also with parentheses around the literal: the block never runs.
fn never_runs_guard(prefix: &[u8]) -> bool {
    fn keyword<'a>(text: &'a [u8], kw: &[u8]) -> Option<&'a [u8]> {
        text.strip_prefix(kw).filter(|rest| !rest.first().copied().is_some_and(is_ident))
    }
    let prefix = keyword(prefix, b"else").map_or(prefix, <[u8]>::trim_ascii_start);
    keyword(prefix, b"if").or_else(|| keyword(prefix, b"while")).is_some_and(|cond| ungrouped(cond) == b"false")
}

/// `text` without the balanced parentheses that wrap all of it (`((false))` gives `false`).
fn ungrouped(mut text: &[u8]) -> &[u8] {
    text = text.trim_ascii();
    while text.first() == Some(&b'(') && matching(text, 0) == Some(text.len() - 1) {
        text = text[1..text.len() - 1].trim_ascii();
    }
    text
}

fn discarding_call_at(b: &[u8], open: usize) -> bool {
    let Some(path) = b.get(open).filter(|&&c| c == b'(').and_then(|_| callee_path(&b[..open])) else { return false };
    let standard = matches!(path.parts.as_slice(), [name] if *name == b"drop")
        || matches!(path.parts.as_slice(), [name, module] if *name == b"drop" && *module == b"mem")
        || matches!(path.parts.as_slice(), [name, module, root] if *name == b"drop" && *module == b"mem" && matches!(*root, b"std" | b"core"));
    if !standard || path.method || !path.complete {
        return false;
    }
    if path.parts.len() != 1 {
        return true;
    }
    let at = path.name;
    if bound_at(b, b"drop", at) {
        return false;
    }
    let modules = ModuleIndex::new(b);
    let module = modules.at(at);
    if words(b, b"use", 0, b.len()).into_iter().any(|kw| {
        let visible =
            modules.at(kw) == module && enclosing_block(b, kw).is_none_or(|(open, _)| open < at && matching(b, open).is_some_and(|close| at < close));
        if !visible {
            return false;
        }
        let tree = norm_words(&b[kw + 3..statement_end(b, kw)]);
        let tree = tree.strip_prefix("::").unwrap_or(&tree);
        use_binds_name(tree, "drop")
            && !["std", "core"]
                .into_iter()
                .any(|root| imported_names(tree, &[root, "mem", "drop"]).into_iter().any(|name| matches!(name, "drop" | "*")))
    }) {
        return false;
    }
    let members: Vec<_> = [(b"impl".as_slice(), 4), (b"trait".as_slice(), 5)]
        .into_iter()
        .flat_map(|(word, len)| {
            words(b, word, 0, b.len()).into_iter().filter_map(move |kw| {
                let before = b[..kw].trim_ascii_end();
                let item = !before.ends_with(b"->")
                    && !matches!(before.last(), Some(b'<' | b':' | b'=' | b','))
                    && enclosing_open(b, kw).is_none_or(|open| b[open] == b'{');
                item.then(|| body_open(b, kw + len)).flatten()
            })
        })
        .collect();
    !words(b, b"fn", 0, b.len()).into_iter().any(|kw| {
        let Some((name, _, body, close)) = item_at(b, kw) else { return false };
        if body < at && at < close && binds_parameter(&b[kw..=body], b"drop") {
            return true;
        }
        let scope = enclosing_block(b, kw).map(|(open, _)| open);
        name == b"drop"
            && modules.at(kw) == module
            && scope.is_none_or(|open| !members.contains(&open) && open < at && matching(b, open).is_some_and(|close| at < close))
    })
}

fn use_binds_name(tree: &str, name: &str) -> bool {
    let mut pending = vec![tree];
    while let Some(tree) = pending.pop() {
        if let Some(open) = tree.find('{') {
            let Some(group) = tree[open + 1..].strip_suffix('}') else { return true };
            pending.extend(split_args(group.as_bytes(), 0, group.len()).into_iter().map(|(from, to)| &group[from..to]));
        } else {
            let leaf = tree.rsplit("::").next().unwrap_or(tree);
            let imported = leaf.rsplit_once(" as ").map_or(leaf, |(_, alias)| alias);
            if imported == name || imported == "*" {
                return true;
            }
        }
    }
    false
}

/// The position of `async` before the block at `open`, and whether it captures by move.
fn async_block_keyword(b: &[u8], from: usize, open: usize) -> Option<(usize, bool)> {
    let head = b[from..open].trim_ascii_end();
    let moved = head.strip_suffix(b"move").filter(|h| h.last().is_some_and(u8::is_ascii_whitespace));
    let head = moved.unwrap_or(head).trim_ascii_end();
    head.strip_suffix(b"async").filter(|h| !h.last().copied().is_some_and(is_ident)).map(|h| (from + h.len(), moved.is_some()))
}

/// Whether the async block whose `async` starts at `kw` and whose body opens at `open` is polled
/// where it is written, by awaiting it or passing it straight to `block_on` (with optional
/// parentheses around the block), so its body has run before the next statement.
fn polled_in_place(b: &[u8], from: usize, kw: usize, open: usize) -> bool {
    matching(b, open).is_some_and(|close| !polled_expression(b, from, kw, close + 1).is_empty())
}

/// Whether `.await` starts at `at`, with optional whitespace or a masked comment between the `.`
/// and the keyword (`. /* poll */ await`), and not `.awaited`.
fn awaits_at(b: &[u8], at: usize) -> bool {
    b.get(at) == Some(&b'.') && {
        let kw = skip_ws(b, at + 1);
        b[kw..].starts_with(b"await") && !b.get(kw + 5).copied().is_some_and(is_ident)
    }
}

/// Where the body of the innermost move closure around `start` that captures `name` ends: neither
/// the closure's parameters nor a `let` in its body before `start` binds `name`. A write to `name`
/// there changes the closure's own copy, which ends with the body.
fn move_closure_copy_end(b: &[u8], from: usize, to: usize, start: usize, name: &str) -> Option<usize> {
    words(b, b"move", from, start).into_iter().rev().find_map(|at| {
        let pipe = Some(skip_ws(b, at + 4)).filter(|&pipe| b.get(pipe) == Some(&b'|'))?;
        let end = (pipe + 1..to).find(|&i| b[i] == b'|')?;
        let body = closure_body_start(b, end, to);
        let mut until = body;
        if b.get(body) == Some(&b'{') {
            until = matching(b, body).unwrap_or(to).min(to);
        } else {
            while until < to && !matches!(b[until], b',' | b';' | b')' | b']' | b'}') {
                until = if matches!(b[until], b'(' | b'[' | b'{') { matching(b, until).unwrap_or(to) + 1 } else { until + 1 };
            }
        }
        let inside = body <= start && start < until;
        let binds = |text: &[u8]| pattern_names(&String::from_utf8_lossy(text)).any(|n| n == name);
        let local = inside
            && words(b, b"let", body, start).into_iter().any(|l| {
                block_close(b, l) > start
                    && (l + 3..start)
                        .find(|&i| b[i] == b'=' && !matches!(b.get(i + 1), Some(b'=' | b'>')) && !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>'))
                        .is_some_and(|eq| binds(&b[l + 3..eq]))
            });
        (inside && !binds(&b[pipe + 1..end]) && !local).then_some(until)
    })
}

/// The function checks whether `start` lies in an uncalled block-bodied closure in `b[from..to]`.
/// A `let` can bind the closure (`let run = || { … };`, also `move` or `async`), store it without
/// a call ([`stored_closure`]), or bind it to `_`, which drops it at once. Definite execution uses
/// [`closure_calls`]; possible execution also follows callback uses.
fn in_uncalled_closure(b: &[u8], from: usize, to: usize, start: usize, active: &[usize], may_run: bool) -> bool {
    closure_execution_sites(b, from, to, start, active, may_run).is_none()
}

fn closure_execution_sites(b: &[u8], from: usize, to: usize, start: usize, active: &[usize], may_run: bool) -> Option<Vec<usize>> {
    let mut depth = 0usize;
    let mut sites = vec![];
    for i in (from..start).rev() {
        match b[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' if depth > 0 => depth -= 1,
            b'{' if depth > 0 => depth -= 1,
            b'{' => {
                // A return type may follow the parameters (`|| -> () { … }`), but not a statement
                // after an earlier closure (`|| -> () {}; {`).
                let head = b[from..i].trim_ascii_end();
                let head = match head.iter().rposition(|&c| c == b'|') {
                    Some(p) if head[p + 1..].trim_ascii_start().starts_with(b"->") && !head[p + 1..].iter().any(|c| matches!(c, b'{' | b'}')) => {
                        &head[..=p]
                    }
                    _ => head,
                };
                let Some(params) = head.strip_suffix(b"|") else { continue };
                let Some(pipe) = params.iter().rposition(|&c| c == b'|') else { continue };
                let text = String::from_utf8_lossy(params[..pipe].trim_ascii_end());
                let (head, asynchronous) = strip_closure_keywords(&text);
                let literal_start = from + head.len();
                // Parentheses around the whole initializer (`let _saved = (|| { … });`), not a call's.
                let head = parenthesized_closure_binding_head(b, from, start, head).filter(|h| h.ends_with('=')).unwrap_or(head);
                let close = matching(b, i).unwrap_or(to);
                if may_run && to <= close {
                    continue;
                }
                let binding = head.strip_suffix('=').and_then(after_let);
                // `let _ = || { … };` drops the closure at once, so nothing can call it.
                let stored = binding.is_some_and(|binding| binding.trim() == "_")
                    || binding.is_none() && stored_closure(b, from, literal_start, close, to, active, asynchronous);
                let Some(name) = binding.and_then(|binding| pattern_names(binding).last()).or_else(|| stored.then(String::new)) else { continue };
                let bound = words(b, b"let", from, from + pipe).last().copied().unwrap_or(from);
                let uses = if stored {
                    vec![]
                } else if may_run {
                    callback_use_sites(b, &name, bound, close + 1, to, asynchronous, 0)
                } else {
                    closure_calls(b, &name, bound, close, to, asynchronous).into_iter().map(|at| CallbackUse { at, gates: vec![at] }).collect()
                };
                let uses: Vec<_> = uses.into_iter().filter(|site| runs_with_assertion_within(b, from, to, site.at, active, may_run)).collect();
                if stored || uses.is_empty() {
                    return None;
                }
                sites.extend(uses.into_iter().flat_map(|site| site.gates));
            }
            _ => {}
        }
    }
    Some(sites)
}

/// The function checks whether the closure ending at `close` is stored without a possible call.
/// It follows aliases in `b[..to]` and rejects uses that cannot run. Known carriers include
/// `Some`, `Ok`, `Err`, `Box::new`, `Rc::new`, and `Arc::new` (`let _saved = Some(|| { … });`).
fn stored_closure(b: &[u8], from: usize, start: usize, close: usize, to: usize, active: &[usize], asynchronous: bool) -> bool {
    let start = skip_ws(b, start);
    let Some((decl, eq, end)) = words(b, b"let", from, start).into_iter().rev().find_map(|decl| {
        let eq = let_pattern_end(b, decl + 3);
        let end = statement_end(b, decl).min(to);
        (eq < start && close < end).then_some((decl, eq, end))
    }) else {
        return false;
    };
    let marker = [0_u8];
    let mut initializer = b[eq + 1..start].to_vec();
    initializer.extend_from_slice(&marker);
    initializer.extend_from_slice(&b[close + 1..end]);
    if !callback_alias(&initializer, &marker, 0) {
        return false;
    }
    let names: Vec<_> = callback_bindings(b, &b[decl + 3..annotation_start(b, decl + 3, eq)], eq + 1, end, 0)
        .into_iter()
        .filter_map(|(name, (first, last))| {
            if first > start || close >= last {
                return None;
            }
            let mut expression = b[first..start].to_vec();
            expression.extend_from_slice(&marker);
            expression.extend_from_slice(&b[close + 1..last]);
            callback_alias(&expression, &marker, 0).then_some(name)
        })
        .collect();
    names.into_iter().all(|name| {
        callback_use_sites(b, &name, decl, end + 1, to, asynchronous, 0)
            .into_iter()
            .all(|site| !runs_with_assertion_within(b, from, to, site.at, active, true))
    })
}

/// For a (whitespace-free) assertion condition: whether it holds on presence checks alone, and
/// whether one of those is a [`weak_table_all`]. Operands joined by `&&` all have to be weak, while
/// one weak side of an `||` is enough, since the assertion passes on that side alone. Conditions
/// nested deeper than 64 operators are not judged. An operand that calls one of `helpers` (asserting
/// helpers called in the condition) is not a presence check, and a weak right side of an `||` does
/// not count when the left side always calls one ([`always_calls`]).
fn census_condition(cond: &str, depth: usize, helpers: &[String]) -> (bool, bool) {
    let or = top_level_at(cond, "||").first().copied();
    if depth > 64 || !cond.contains(".all(") {
        (false, false)
    } else if cond.starts_with('(') && matching(cond.as_bytes(), 0) == Some(cond.len() - 1) {
        census_condition(&cond[1..cond.len() - 1], depth + 1, helpers)
    } else if let Some(at) = or.or_else(|| top_level_at(cond, "&&").first().copied()) {
        let side = |s: &str| {
            if s.contains(".all(") {
                census_condition(s, depth + 1, helpers)
            } else {
                (weak_predicate(s) && !calls_any(s, helpers) && !rejects(s.as_bytes()), false)
            }
        };
        let (l, r) = (side(&cond[..at]), side(&cond[at + 2..]));
        let r = if or.is_some() && (always_calls(&cond[..at], helpers, depth) || rejects(&cond.as_bytes()[..at])) { (false, false) } else { r };
        if or.is_none() {
            (l.0 && r.0, l.1 || r.1)
        } else if l == (true, true) || r == (true, true) {
            (true, true)
        } else {
            (l.0 || r.0, false)
        }
    } else {
        let table = weak_table_all(cond, helpers);
        (table || weak_predicate(cond) && !calls_any(cond, helpers), table)
    }
}

/// Whether evaluating the (whitespace-free) condition `s` always calls one of `helpers`: a call
/// behind a top-level `&&` or `||` runs only on one outcome of the operand before it, so only the
/// first operand of either counts.
fn always_calls(s: &str, helpers: &[String], depth: usize) -> bool {
    if depth > 64 {
        false
    } else if s.starts_with('(') && matching(s.as_bytes(), 0) == Some(s.len() - 1) {
        always_calls(&s[1..s.len() - 1], helpers, depth + 1)
    } else if let Some(at) = top_level_at(s, "||").first().copied().or_else(|| top_level_at(s, "&&").first().copied()) {
        always_calls(&s[..at], helpers, depth + 1)
    } else if let Some(&at) = top_level_at(s, "{").first()
        && let Some(cond) = s[..at].strip_prefix("if").or_else(|| s[..at].strip_prefix("match"))
    {
        // An `if` or `match` always runs only its condition or scrutinee, the text before its
        // first block; a call inside one arm may be skipped. Without whitespace the keyword runs
        // into the condition (`ifverify()`); the text before the block is also checked whole, for
        // a name that only starts with the keyword.
        always_calls(cond, helpers, depth + 1) || always_calls(&s[..at], helpers, depth + 1)
    } else if s.starts_with('{') && matching(s.as_bytes(), 0) == Some(s.len() - 1) {
        // A plain block runs each of its statements in order.
        block_statements(&s[1..s.len() - 1]).into_iter().any(|st| always_calls(st, helpers, depth + 1))
    } else {
        calls_any(s, helpers)
    }
}

/// The statements of a (whitespace-free) block body: split at each top-level `;` and after each
/// top-level `}` that no `else` follows (`if a{x();}y();` is two statements).
fn block_statements(body: &str) -> Vec<&str> {
    let b = body.as_bytes();
    let (mut out, mut depth, mut start) = (vec![], 0i32, 0);
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        let end = depth == 0 && (c == b';' || c == b'}' && !body[i + 1..].starts_with("else"));
        if end {
            out.push(&body[start..=i]);
            start = i + 1;
        }
    }
    out.push(&body[start..]);
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

/// Whether `s` calls a function or method named in `names`, with or without a turbofish.
fn calls_any(s: &str, names: &[String]) -> bool {
    names.iter().any(|n| {
        [format!("{n}("), format!("{n}::<")]
            .iter()
            .any(|call| s.match_indices(call.as_str()).any(|(at, _)| at == 0 || !is_ident(s.as_bytes()[at - 1])))
    })
}

/// Whether a (whitespace-free) `.all(…)` predicate checks only presence. A predicate that calls one
/// of `helpers` is weak only when a presence check can pass without the helper running: a weak left
/// side of an `||`, a weak right side after a left side that calls no helper, or weak operands on
/// both sides of an `&&`.
fn presence_only(pred: &str, helpers: &[String], depth: usize) -> bool {
    let body = pred.strip_prefix('|').and_then(|r| r.split_once('|')).map_or(pred, |(_, body)| body);
    let (or, and) = (top_level_at(body, "||").first().copied(), top_level_at(body, "&&").first().copied());
    if !calls_any(pred, helpers) {
        weak_predicate(pred)
    } else if depth > 64 {
        false
    } else if body.starts_with('(') && matching(body.as_bytes(), 0) == Some(body.len() - 1) {
        presence_only(&body[1..body.len() - 1], helpers, depth + 1)
    } else if let Some(at) = or {
        let left = &body[..at];
        presence_only(left, helpers, depth + 1) || !calls_any(left, helpers) && presence_only(&body[at + 2..], helpers, depth + 1)
    } else if let Some(at) = and {
        presence_only(&body[..at], helpers, depth + 1) && presence_only(&body[at + 2..], helpers, depth + 1)
    } else {
        false
    }
}

/// Whether a (whitespace-free) operand is exactly `TABLE.iter().all(…)` with a presence-only predicate.
fn weak_table_all(op: &str, helpers: &[String]) -> bool {
    let Some(&i) = top_level_at(op, ".all(").last() else { return false };
    let receiver = op[..i].trim_end_matches(".iter()").trim_end_matches(".into_iter()");
    let rest = &op[i + ".all(".len()..];
    let end = arg_end(rest);
    // A rejection call checks something only on the branches that run it, like an asserting helper.
    let checks: Vec<String> = helpers.iter().cloned().chain(["unwrap_err".into(), "expect_err".into()]).collect();
    rest[end..] == *")" && whole_table(receiver) && !calls_any(&op[..i], helpers) && presence_only(&rest[..end], &checks, 0)
}

/// Whether `body` calls `.unwrap_err()` or `.expect_err(`, with any whitespace inside the call.
fn rejects(body: &[u8]) -> bool {
    let tight: Vec<u8> = body.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
    contains(&tight, b".unwrap_err()") || contains(&tight, b".expect_err(")
}

/// The `{` that opens a `for` loop's body: the first one outside brackets after `from`.
fn loop_open(m: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut i = from;
    while i < to {
        match m[i] {
            b'{' => return Some(i),
            b'(' | b'[' => i = matching(m, i)? + 1,
            b';' => return None,
            _ => i += 1,
        }
    }
    None
}

/// Calls whose name says they return a whole table.
const TABLE_CALLS: &[&str] = &["all", "catalog", "registry", "presets", "swatches", "entries", "variants", "commands", "builtins", "palette"];

/// Whether a (whitespace-free) loop source names a whole table: a `SCREAMING_CASE` constant, an
/// `ALL`, `all()`, `iter()` or `variants()` on a type, or a call named like a catalog.
fn whole_table(src: &str) -> bool {
    let src = src.trim_start_matches('&');
    let head: &str = src.split(['.', '(', '[']).next().unwrap_or("");
    let restricted = [
        ".take(",
        ".skip(",
        ".filter(",
        ".filter_map(",
        ".take_while(",
        ".skip_while(",
        ".map_while(",
        ".step_by(",
        ".nth(",
        ".first(",
        ".last(",
        ".rev().take(",
        "[",
    ];
    let chain = &src[head.len()..];
    // A `zip` stops at its shorter side and a `flat_map` yields what its closure's iterator yields,
    // so a restricted iterator inside either bounds the loop too, as does a range zipped in.
    let bounded_inside = [".zip(", ".flat_map("].iter().any(|adapter| {
        top_level_at(chain, adapter).into_iter().any(|at| {
            let open = at + adapter.len() - 1;
            matching(chain.as_bytes(), open).is_none_or(|close| {
                let inner = &chain[open + 1..close];
                let range = unparenthesized(inner.trim_end_matches(','));
                restricted.iter().any(|r| inner.contains(r))
                    || *adapter == ".zip(" && top_level_at(range, "..").first().is_some_and(|&at| !range[at + 2..].trim_start_matches('=').is_empty())
            })
        })
    });
    if bounded_inside || restricted.iter().any(|r| top_level_contains(chain, r)) {
        return false;
    }
    let last = head.rsplit("::").next().unwrap_or("");
    let screaming = last.len() > 1
        && last.bytes().any(|c| c.is_ascii_uppercase())
        && last.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_');
    let segments: Vec<&str> = head.split("::").collect();
    let on_type = segments.len() > 1 && segments[segments.len() - 2].starts_with(|c: char| c.is_ascii_uppercase());
    let type_table = on_type && matches!(last, "ALL" | "all" | "iter" | "variants" | "VARIANTS" | "value_variants");
    let named = src[head.len()..].starts_with("()")
        && TABLE_CALLS.iter().any(|n| last == *n || last.ends_with(&format!("_{n}")) || last.starts_with(&format!("{n}_")));
    screaming || type_table || named
}

/// Whether `pat` starts at a position of `s` outside every bracket, so an adapter inside a closure
/// does not count as one on the outer iterator chain.
fn top_level_contains(s: &str, pat: &str) -> bool {
    !top_level_at(s, pat).is_empty()
}

/// The byte offsets where `pat` starts in `s` outside every bracket.
fn top_level_at(s: &str, pat: &str) -> Vec<usize> {
    let (s, pat) = (s.as_bytes(), pat.as_bytes());
    let mut depth = 0i32;
    let mut found = vec![];
    for (i, c) in s.iter().enumerate() {
        if depth == 0 && s[i..].starts_with(pat) {
            found.push(i);
        }
        depth += match c {
            b'(' | b'[' | b'{' => 1,
            b')' | b']' | b'}' => -1,
            _ => 0,
        };
    }
    found
}

/// Predicates and comparisons that every entry passes by construction.
const PRESENCE: &[&str] = &[".is_some()", ".is_ok()", ".is_empty()", ".contains(", ".contains_key(", ".len()>0", ".starts_with(", ".is_finite()"];

/// Calls on one side of an equality that turn an entry back into itself.
const ROUND_TRIP: &[&str] = &["parse", "from_str", "from_id", "from_name", "from_key", "by_id", "by_name", "lookup", "find"];

/// Whether every operand of a (whitespace-free) condition or closure is a presence check alone.
fn weak_predicate(pred: &str) -> bool {
    weak_predicate_within(pred, 0)
}

/// [`weak_predicate`] for at most 64 levels of nesting; deeper conditions are not judged, as in
/// [`census_condition`].
fn weak_predicate_within(pred: &str, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    let pred = pred.strip_prefix('|').and_then(|r| r.split_once('|')).map_or(pred, |(_, body)| body);
    if pred.starts_with('(') && matching(pred.as_bytes(), 0) == Some(pred.len() - 1) {
        return weak_predicate_within(&pred[1..pred.len() - 1], depth + 1);
    }
    if let Some(at) = boolean_split(pred) {
        return weak_predicate_within(&pred[..at], depth + 1) && weak_predicate_within(&pred[at + 2..], depth + 1);
    }
    let negated = (pred.len() - pred.trim_start_matches('!').len()) % 2 == 1;
    let pred = pred.trim_start_matches('!');
    // A negated check is a presence check only for `!….is_empty()`; `!….is_ok()` checks a rejection.
    if negated && !pred.ends_with(".is_empty()") {
        return false;
    }
    if let Some(list) = pred.strip_suffix(".len()>0") {
        return !list.contains(['=', '<', '>']);
    }
    let compares = pred.contains("==") || pred.contains("!=") || pred.contains(['<', '>']) && !pred.contains("::<");
    !compares
        && PRESENCE.iter().any(|p| match p.strip_suffix('(') {
            Some(call) => pred.rfind(p).is_some_and(|at| matching(pred.as_bytes(), at + call.len()) == Some(pred.len() - 1)),
            None => pred.ends_with(p),
        })
}

/// Whether an assertion in a loop over entries bound to `var` checks only presence, or compares
/// a lookup or parse with the entry itself. `args` are written as [`norm_words`] gives them.
fn weak_census_check(name: &str, args: &[String], var: &str) -> bool {
    match guard_arg_count(name) {
        1 => args.first().is_some_and(|a| weak_predicate(&a.replace(' ', ""))),
        2 if name.ends_with("_ne") => false,
        2 => match args {
            [a, b, ..] => (round_trip_call(a, var) && is_entry(b, var)) || (round_trip_call(b, var) && is_entry(a, var)),
            _ => false,
        },
        _ => false,
    }
}

/// Whether an operand ([`norm_words`]) is the result of one of [`ROUND_TRIP`], called by its whole
/// name with only a path or receiver before it (no arithmetic) and followed only by unwrapping (`.unwrap()`, `.ok()`, `.expect(…)`, `?` and the like), so
/// the operand is the parsed or looked-up entry itself and not a value derived from it. The call's
/// arguments (`Kind::from_id(k.id())`) or its receiver (`k.parse()`) must read the loop entry `var`;
/// a lookup of a fixed key is not a round trip of the entry.
fn round_trip_call(op: &str, var: &str) -> bool {
    let mut op = op.trim_start_matches(['&', '*']);
    loop {
        let wraps = |w: &&str| op.starts_with(*w) && matching(op.as_bytes(), w.len() - 1) == Some(op.len() - 1);
        let inner = ["Some(", "Ok(", "("].iter().find(|w| wraps(w)).map(|w| &op[w.len()..op.len() - 1]);
        match inner {
            Some(inner) => op = inner.trim_start_matches(['&', '*']),
            None => break,
        }
    }
    ROUND_TRIP.iter().any(|r| {
        op.match_indices(&format!("{r}(")).any(|(at, _)| {
            let open = at + r.len();
            !op.as_bytes()[..at].last().copied().is_some_and(is_ident)
                && !op[..at].contains(['+', '-', '*', '/', '%', '^', '|', '!', '=', ',', '&'])
                && matching(op.as_bytes(), open).is_some_and(|close| {
                    // The entry is read in the arguments (`Kind::from_id(k.id())`) or is the receiver (`k.parse()`).
                    let receiver = op[..at].strip_suffix('.').is_some_and(|r| reads_ident(r, var));
                    only_unwraps(&op[close + 1..]) && (receiver || reads_ident(&op[open + 1..close], var))
                })
        })
    })
}

/// Whether `s`, written as [`norm_words`] gives it, reads the binding `var`: a whole word that is not
/// a field or path segment (`config.k`, `m::k`), alone or cast (`k as usize`). `kasusize` is one word.
fn reads_ident(s: &str, var: &str) -> bool {
    let b = s.as_bytes();
    !var.is_empty()
        && s.match_indices(var).any(|(at, _)| {
            let end = at + var.len();
            let field = at > 0 && b[at - 1] == b'.' && !(at > 1 && b[at - 2] == b'.');
            let path = at > 1 && &b[at - 2..at] == b"::";
            !(at > 0 && is_ident(b[at - 1])) && !field && !path && !b.get(end).copied().is_some_and(is_ident)
        })
}

/// Whether a (whitespace-free) call suffix only unwraps or copies the call's result.
fn only_unwraps(mut rest: &str) -> bool {
    const UNWRAPS: &[&str] = &[".unwrap()", ".ok()", ".copied()", ".cloned()", ".clone()", ".as_ref()", ".as_deref()", "?"];
    loop {
        let next = match UNWRAPS.iter().find_map(|s| rest.strip_prefix(s)) {
            Some(r) => Some(r),
            None if rest.starts_with(".expect(") => matching(rest.as_bytes(), ".expect".len()).map(|close| &rest[close + 1..]),
            None => None,
        };
        match next {
            _ if rest.is_empty() => break true,
            Some(r) => rest = r,
            None => break false,
        }
    }
}

/// Whether an operand is the loop entry itself: `x`, `*x`, `&x`, `Some(x)`, `Ok(x)` or `x.clone()`.
fn is_entry(op: &str, var: &str) -> bool {
    let mut op = op.trim_start_matches(['&', '*']);
    for wrap in ["Some(", "Ok("] {
        if let Some(inner) = op.strip_prefix(wrap).and_then(|r| r.strip_suffix(')')) {
            op = inner.trim_start_matches(['&', '*']);
        }
    }
    !var.is_empty() && op.trim_end_matches(".clone()") == var
}

/// The number of condition or compared operands in a standard assertion macro.
fn guard_arg_count(name: &str) -> usize {
    match name {
        "assert" | "debug_assert" | "prop_assert" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" | "prop_assert_eq" | "prop_assert_ne" => 2,
        _ => 0,
    }
}

/// Blanks `.all(…)` predicates so their checks do not guard the collection.
fn strip_all_predicates(body: &mut [u8]) {
    for at in words(body, b"all", 0, body.len()) {
        let method = body[..at].trim_ascii_end().ends_with(b".");
        let open = skip_ws(body, at + 3);
        let Some(close) = (method && body.get(open) == Some(&b'(')).then(|| matching(body, open)).flatten() else { continue };
        blank(body, at, close + 1);
    }
}

/// Where test code accesses an item in a way that fails on an empty collection: a first item, or an
/// index written as a number, for the assertion at `until` in `body`. The flag is true for an access
/// whose collection is not a plain local (`rows()[0]`), which counts for every collection; the list
/// names the plain locals that such accesses read (`expected` of `expected[1]`), each with the
/// number of items the access shows it has (`expected[1]` shows two).
fn first_item_guard(body: &[u8], sizes: &Sizes, until: usize) -> (bool, Vec<(String, usize)>) {
    let compact = norm(body);
    // Where each byte of `compact` sits in `body`.
    let spots: Vec<usize> = body.iter().enumerate().filter(|(_, c)| !c.is_ascii_whitespace()).map(|(i, _)| i).collect();
    let (mut any, mut roots) = (false, vec![]);
    let mut add = |head: &str, items: usize| match chain_root(head) {
        Some(root) => roots.push((root.to_owned(), items)),
        None => any = true,
    };
    let unwrapped = [".first().unwrap()", ".first().expect(", ".next().unwrap()", ".next().expect("];
    let indexed = compact.match_indices('[').filter(|&(at, _)| {
        let digits = compact[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let end = at + 1 + digits;
        if digits == 0 || compact.as_bytes().get(end) != Some(&b']') {
            return false;
        }
        // `rows()[2].iter().all(…)` runs `.all` over the item: the access checks `rows()`, not what
        // `.all` reads. An item iterated for another call (`rows[0].iter().sum()`) still shows that
        // `rows` has items. [`strip_all_predicates`] has blanked each `.all(…)` call, so its chain
        // ends at the `.` before it.
        let b = compact.as_bytes();
        let mut chain = end + 1;
        while let Some(&c) = b.get(chain) {
            chain = match c {
                b'(' | b'[' => match matching(b, chain) {
                    Some(close) => close + 1,
                    None => break,
                },
                // Turbofish arguments (`.as_chunks::<2>()`) are part of the call.
                b'<' if compact[..chain].ends_with("::") => match skip_turbofish(b, chain - 2) {
                    next if next > chain => next,
                    _ => break,
                },
                c if is_ident(c) || c >= 0x80 || matches!(c, b'.' | b':') => chain + 1,
                _ => break,
            };
        }
        let calls = &compact[end + 1..chain];
        // The item itself, or an iterator taken from it (`rows[1].by_ref()`), can also be the `.all`
        // receiver: then it does not guard the assertion it is in, though an earlier access still
        // shows `rows` has items.
        let in_assertion = spots.get(at).is_some_and(|&p| p >= until);
        let all_over_item = calls.ends_with('.')
            && (in_assertion
                || [".iter()", ".into_iter()", ".iter_mut()", ".windows(", ".chunks(", ".chunks_exact(", ".as_chunks::<", ".as_rchunks::<"]
                    .iter()
                    .any(|m| calls.starts_with(m)));
        // The access shows items only until code before the assertion at `until` may shrink or
        // replace the local it indexes (`let _item = xs[1]; xs.clear();`). That is checked on the
        // masked text, where `let xs` and `&mut xs` keep their spaces.
        let receiver = &b[receiver_start(b, at)..at];
        let after_access = spots.get(chain).copied().unwrap_or(body.len());
        let local = std::str::from_utf8(receiver).is_ok_and(plain_local);
        let shrunk = local && may_shrink(&body[..until.max(after_access)], receiver, after_access);
        // An access after the assertion shows items only while nothing between them changes the
        // count (`assert!(xs.iter().all(…)); xs.push(1); let _ = xs[0];`).
        let access = spots.get(at).copied().unwrap_or(body.len());
        let changed = local && access > until && may_change(&body[..access], receiver, until, false);
        !all_over_item && !shrunk && !changed && array_literal_len(&compact[..=end], sizes).is_none_or(|n| n == 0)
    });
    for (at, matched) in indexed.chain(unwrapped.iter().flat_map(|g| compact.match_indices(g))) {
        // `xs[k]` shows `k + 1` items; a first-item unwrap shows one.
        let items = if matched == "[" {
            compact[at + 1..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .fold(0usize, |n, d| n.saturating_mul(10).saturating_add(usize::from(d - b'0')))
                .saturating_add(1)
        } else {
            1
        };
        add(&compact[..at], items);
    }
    (any || panicking_first_binding(body), roots)
}

/// Whether a `let Some(…) = ….first() else { panic!(…) }` binding checks for an item.
fn panicking_first_binding(body: &[u8]) -> bool {
    words(body, b"let", 0, body.len()).into_iter().any(|at| {
        let rest = &body[at + 3..];
        let Some(otherwise) = words(rest, b"else", 0, rest.len()).first().copied() else { return false };
        let binding = norm(&rest[..otherwise]);
        let Some(close) = binding.strip_prefix("Some(").and_then(|_| matching(binding.as_bytes(), 4)) else { return false };
        let Some(value) = binding[close + 1..].strip_prefix('=') else { return false };
        let first = value.ends_with(".first()") || value.ends_with(".next()");
        first && !value.contains([';', '{', '}']) && norm(&rest[otherwise + 4..]).starts_with("{panic!(")
    })
}

/// Whether a (masked, whitespace-free) condition holds an `.all(…)` that an empty collection would
/// pass by mistake. Left out: a negated result, a closure that says no item matches (whole
/// negations or `!=` comparisons joined only by `&&`), and a collection the test shows cannot be
/// empty ([`least_items`]).
fn unguarded_all(cond: &str, body: &[u8], sizes: &Sizes) -> bool {
    all_with_polarity(cond, true, body, sizes)
}

/// Tracks negation through boolean operands and comparisons with `false`.
fn all_with_polarity(cond: &str, positive: bool, body: &[u8], sizes: &Sizes) -> bool {
    if cond.starts_with('(') && matching(cond.as_bytes(), 0) == Some(cond.len() - 1) {
        return all_with_polarity(&cond[1..cond.len() - 1], positive, body, sizes);
    }
    if let Some(at) = boolean_split(cond) {
        return all_with_polarity(&cond[..at], positive, body, sizes) || all_with_polarity(&cond[at + 2..], positive, body, sizes);
    }
    if let Some(expr) = cond.strip_suffix("==false").or_else(|| cond.strip_prefix("false==")) {
        return all_with_polarity(expr, !positive, body, sizes);
    }
    if let Some(expr) = cond.strip_prefix('!') {
        return all_with_polarity(expr, !positive, body, sizes);
    }
    positive && positive_all(cond, body, sizes)
}

/// Finds a boolean operator outside parentheses, brackets and braces.
fn boolean_split(cond: &str) -> Option<usize> {
    let b = cond.as_bytes();
    let mut at = 0;
    while at < b.len() {
        if b[at..].starts_with(b"&&") || b[at..].starts_with(b"||") {
            return Some(at);
        }
        at = if matches!(b[at], b'(' | b'[' | b'{') { matching(b, at)? + 1 } else { at + 1 };
    }
    None
}

fn positive_all(cond: &str, test_body: &[u8], sizes: &Sizes) -> bool {
    cond.match_indices(".all(").any(|(i, _)| {
        let rest = &cond[i + ".all(".len()..];
        let arg = &rest[..arg_end(rest)];
        let body = arg.strip_prefix('|').and_then(|r| r.split_once('|')).map_or(arg, |(_, body)| body);
        let none_match = not_equal_conjunction(body);
        let (receiver, need) = receiver_need(&cond[..i], sizes);
        // A parenthesized range of literals or constants: `(0..3).all(…)`.
        let range = if receiver.starts_with('(') { expr_len(receiver, sizes, "") } else { 0 };
        let known = least_items(receiver, test_body, sizes).max(range);
        !none_match && known < need && !(need == 1 && (pinned_source(receiver, test_body, sizes) || fixed_table_call(receiver, test_body, sizes)))
    })
}

/// Whether an earlier equality assertion compares what `receiver` is made from with a non-empty
/// literal: a plain local whose binding reads `receiver` (`let got = r.items()….collect();
/// assert_eq!(got, [a, b])` before `r.items().iter().all(…)`, with `got` unchanged in between), or
/// the same call `receiver` is bound to (`let gaps = gaps(&word); assert_eq!(gaps(&word), [a, b])`).
fn pinned_source(receiver: &str, body: &[u8], sizes: &Sizes) -> bool {
    let r = array_receiver(receiver);
    let init = |name: &str, at: usize| let_init(body, name, at).and_then(|(init, _)| init);
    // For a receiver bound to `f(&x)`: the call `f(&x)`, `x`, and where the binding of `x` it reads ends.
    let source = if plain_local(r) {
        let_init(body, r, body.len()).and_then(|(init, bound)| {
            let (text, _) = init?;
            let s = single_local_arg(&text)?.to_owned();
            if binds(&body[bound..], s.as_bytes()) {
                return None;
            }
            let at = let_init(body, &s, bound).map_or(0, |(_, at)| statement_end(body, at));
            let end = statement_end(body, bound);
            Some((norm(text.as_bytes()), s, at, sizes.literals(let_value(body, bound, end), end)))
        })
    } else {
        None
    };
    macro_calls(body, 0, body.len()).into_iter().any(|a| {
        if !["assert_eq", "debug_assert_eq", "prop_assert_eq"].contains(&a.name.as_str()) || a.args.len() < 2 || !body_level_statement(body, a.at) {
            return false;
        }
        let (left, right) = (norm(&body[a.args[0].0..a.args[0].1]), norm(&body[a.args[1].0..a.args[1].1]));
        [(&left, &right, a.args[0]), (&right, &left, a.args[1])].into_iter().any(|(pinned, literal, (from, to))| {
            if literal_len(literal, sizes) == 0 {
                return false;
            }
            // The binding keeps the receiver's items (`r.items().iter().map(…).collect()`), nothing
            // changes the binding before the assertion, and nothing changes the receiver's source
            // or a local it passes as a selector (`r.items(active)`) from the binding on.
            let read = !plain_local(r)
                && plain_local(pinned)
                && init(pinned, a.at).is_some_and(|(_, at)| {
                    let bound = statement_end(body, at);
                    let root = root_local(r);
                    let root_from = let_init(body, root, at).map_or(0, |(_, pos)| statement_end(body, pos));
                    // The initializer as written, compared in the receiver's whitespace-free form;
                    // its selectors are read where words stay apart (`i as usize` names `i`).
                    let eq = body[at..bound.min(body.len())].iter().position(|&c| c == b'=').map_or(bound, |p| at + p + 1);
                    let raw = &body[eq..bound.min(body.len())];
                    let raw = &raw[..raw.iter().rposition(|&c| c != b';' && !c.is_ascii_whitespace()).map_or(0, |p| p + 1)];
                    let worded = norm_words(raw);
                    let mut kept = 0;
                    let base_words: String = worded
                        .chars()
                        .take_while(|c| {
                            let more = kept < r.len();
                            if more && *c != ' ' {
                                kept += c.len_utf8();
                            }
                            more
                        })
                        .collect();
                    keeping_base(&norm(raw), true) == r
                        && sizes.receiver_literals(r).is_some_and(|want| sizes.literals(let_value(body, at, bound), bound).starts_with(&want))
                        && !touched_after(&body[..a.at], pinned, bound, pinned)
                        && !touched_after(body, root, bound, r)
                        && selector_locals(&base_words).into_iter().all(|s| s == root || !selector_touched(body, s, bound))
                        && !gives_alias(&body[..at], root, root_from)
                });
            // The assertion compares the same call the receiver is bound to (`gaps(&word)`), so its
            // literal is what the receiver holds.
            // Literal arguments (`r.items("active")`) are masked, so they are compared from the source.
            read || source
                .as_ref()
                .is_some_and(|(call, s, at, lits)| pinned == call && *lits == sizes.literals(from, to) && !touched_after(body, s, *at, r))
        })
    })
}

/// Whether an expression starts a statement of the test body or a plain nested block. A block
/// still open at the end of `body` also holds the code that follows `body` (the assertion a caller
/// passes `body` up to), so a statement in it runs whenever that code runs.
fn body_level_statement(body: &[u8], mut at: usize) -> bool {
    while body[..at].trim_ascii_end().ends_with(b"::") {
        at = body[..at].trim_ascii_end().len() - 2;
        at = body[..at].trim_ascii_end().len();
        while at > 0 && is_ident(body[at - 1]) {
            at -= 1;
        }
    }
    let mut statement = true;
    let mut i = 0;
    while i < at {
        match body[i] {
            b'{' if statement => {}
            b'(' | b'[' | b'{' => match matching(body, i) {
                Some(close) if close < at => {
                    statement = body[i] == b'{';
                    i = close + 1;
                    continue;
                }
                None => statement = body[i] == b'{',
                Some(_) => return false,
            },
            b';' | b'}' => statement = true,
            c if c.is_ascii_whitespace() => {}
            _ => statement = false,
        }
        i += 1;
    }
    statement
}

/// Where the value of the `let` at `at` starts: after its `=`, past the pattern and any type
/// annotation; `end` when it has none.
fn let_value(body: &[u8], at: usize, end: usize) -> usize {
    let mut i = at + 3;
    while i < end {
        match body[i] {
            b'(' | b'[' | b'{' => i = matching(body, i).map_or(end, |close| close + 1),
            b'=' if !matches!(body.get(i + 1), Some(b'=' | b'>')) => return i + 1,
            _ => i += 1,
        }
    }
    end
}

/// Whether `body[from..]` may keep a second handle to the local `name` that can change what it
/// holds later: a `let` that binds it or a borrow of it (`let b = &r;`), or a clone of it
/// (`r.clone()`, `Rc::clone(&r)`) anywhere. A borrow that ends with its call (`populate(&mut r)`)
/// and a method call on it (`r.push(1)`, `let n = r.len();`) do not.
fn gives_alias(body: &[u8], name: &str, from: usize) -> bool {
    if !plain_local(name) {
        return true;
    }
    words(body, name.as_bytes(), from.min(body.len()), body.len()).into_iter().any(|at| {
        let statement = body[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        let raw = body[statement..at].trim_ascii_start();
        let head = norm(&body[statement..at]);
        // `let b = &r;`, `let b = &mut r;` or `let b = r;` keeps the local itself; `let n = r.len();` reads it.
        let whole = matches!(body.get(skip_ws(body, at + name.len())), Some(b';' | b',' | b')') | None);
        let bound = raw.strip_prefix(b"let").is_some_and(|r| !r.first().copied().is_some_and(is_ident))
            && whole
            && ["=&", "=&mut", "="].iter().any(|end| head.ends_with(end));
        let cloned = body[skip_ws(body, at + name.len())..].starts_with(b".clone()")
            || ["Rc::clone(&", "Arc::clone(&"].iter().any(|call| head.ends_with(call));
        // A clone passed straight to `drop`, or bound to `_`, is gone before the snapshot.
        let dropped = ["drop(", "drop(Rc::clone(&", "drop(Arc::clone(&"].iter().any(|call| head.ends_with(call))
            || head.starts_with("let_=")
            || head.starts_with("let_:");
        if !(bound || (cloned && !dropped)) {
            return false;
        }
        // A handle made in a block that closes before the snapshot, or a bound one dropped before
        // it, is gone too.
        let mut block = enclosing_open(body, at);
        while let Some(open) = block.filter(|&o| body[o] != b'{') {
            block = enclosing_open(body, open);
        }
        if block.is_some_and(|open| matching(body, open).is_some()) {
            return false;
        }
        let pattern = raw.strip_prefix(b"let").map(<[u8]>::trim_ascii_start).unwrap_or_default();
        let pattern = pattern.strip_prefix(b"mut ").map_or(pattern, <[u8]>::trim_ascii_start);
        let alias = &pattern[..pattern.iter().take_while(|&&c| is_ident(c)).count()];
        let dropped_later = !alias.is_empty()
            && words(body, alias, statement_end(body, at), body.len())
                .into_iter()
                .any(|use_at| body[..use_at].trim_ascii_end().strip_suffix(b"(").is_some_and(|h| h.trim_ascii_end().ends_with(b"drop")));
        !dropped_later
    })
}

/// The local a receiver path starts from: `r` of `r.items()`.
fn root_local(expr: &str) -> &str {
    let end = expr.bytes().take_while(|&c| is_ident(c)).count();
    &expr[..end]
}

/// Whether a prefix ends in field access or a path separator, rather than a range operator.
fn field_or_path(prefix: &[u8]) -> bool {
    let prefix = prefix.trim_ascii_end();
    prefix.ends_with(b"::") || (prefix.ends_with(b".") && !prefix.ends_with(b".."))
}

/// Whether code after `from` may change the selector local `name` ([`touched_after`]). A field
/// or a path segment of the same name (`settings.active`, `mode::active`) is another value.
fn selector_touched(body: &[u8], name: &str, from: usize) -> bool {
    let mut own = body.to_vec();
    for at in words(body, name.as_bytes(), from, body.len()) {
        let before = body[..at].trim_ascii_end();
        if field_or_path(before) {
            blank(&mut own, at, at + name.len());
        }
    }
    touched_after(&own, name, from, name)
}

/// The plain locals an expression passes as call arguments or indexes after its root
/// (`active` in `r.items(active)`, `i` in `rows[i]`): not method or field names, path segments,
/// called names, closure parameters, turbofish arguments or `true` and `false`.
fn selector_locals(expr: &str) -> Vec<&str> {
    let b = expr.as_bytes();
    let mut out = vec![];
    // Closure parameter lists (`|j|`, `|a, b|`) with the end of each closure's body: a `|` where an
    // operand starts opens one, and the next `|` closes it. A `|` after an operand is bitwise or
    // (`i | 0`). The body runs to the `,` or closing bracket that ends the closure's argument.
    let mut params: Vec<(usize, usize, usize)> = vec![];
    let mut i = 0;
    while i < b.len() {
        // Bytes, not `&str` slices: `i` can sit inside a non-ASCII character (`café`).
        let before = b[..i].trim_ascii_end();
        let opens = matches!(before.last(), None | Some(b'(' | b',' | b'=' | b'{' | b'[' | b';')) || before.ends_with(b"move");
        if let Some(close) = (b[i] == b'|' && opens).then(|| expr[i + 1..].find('|')).flatten() {
            let close = i + 1 + close;
            let mut depth = 0usize;
            let mut body_end = b.len();
            let mut k = close + 1;
            while k < b.len() {
                // A comma between turbofish arguments (`pick::<u8, u16>(i)`) does not end the body.
                let past = skip_turbofish(b, k);
                if past > k {
                    k = past;
                    continue;
                }
                match b[k] {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' if depth == 0 => {
                        body_end = k;
                        break;
                    }
                    b')' | b']' | b'}' => depth -= 1,
                    b',' if depth == 0 => {
                        body_end = k;
                        break;
                    }
                    _ => {}
                }
                k += 1;
            }
            params.push((i, close, body_end));
            i = close + 1;
        } else {
            i += 1;
        }
    }
    let mut at = b.iter().take_while(|&&c| name_byte(c)).count();
    while at < b.len() {
        // Turbofish arguments (`pick::<u8, u16>`) name types, not locals.
        let past = skip_turbofish(b, at);
        if past > at {
            at = past;
            continue;
        }
        if !name_byte(b[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < b.len() && name_byte(b[at]) {
            at += 1;
        }
        let word = &expr[start..at];
        let before = expr[..start].trim_end();
        let after = expr[at..].trim_start();
        // A closure parameter, in its list or in the closure's body; an argument before the closure
        // (`r.items(i, |i| i > 0)`) or after it (`r.items(|i| i > 0, i)`) is still the outer local.
        let param = params.iter().any(|&(open, close, body_end)| {
            (open < start && start < close)
                || (start > close && start < body_end && expr[open + 1..close].split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|p| p == word))
        });
        let named = param || field_or_path(before.as_bytes()) || before.ends_with(':') || after.starts_with(['(', '!', ':']);
        if local_name(word) && !named && !matches!(word, "true" | "false" | "as" | "mut") && !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

/// Whether code after `from` uses `name` other than through a read-only use of `receiver`, a shared
/// borrow `&name` read in an assertion, or a getter named `len`, `is_empty` or
/// ending in `_count`. Other uses, including assertion arguments, may change what it holds.
/// A read bound to another local or passed to a call outside an assertion may give out an alias.
fn touched_after(body: &[u8], name: &str, from: usize, receiver: &str) -> bool {
    if !local_name(name) {
        return true;
    }
    words(body, name.as_bytes(), from, body.len()).into_iter().any(|at| {
        let rest = norm(&body[at..statement_end(body, at)]);
        let head = body[..at].trim_ascii_end();
        // A shared borrow reads the value in an assertion or in the receiver's own binding; passed to
        // a call elsewhere (`reset(&r);`, `let old = reset(&r);`), it may change what an
        // interior-mutable value holds.
        let statement = body[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        let raw = body[statement..at].trim_ascii_start();
        let macro_name = &raw[..raw.iter().take_while(|&&c| is_ident(c)).count()];
        let assertion = raw.get(macro_name.len()) == Some(&b'!')
            && PLAIN_ASSERTS.iter().any(|p| macro_name.strip_prefix(p.as_bytes()).is_some_and(|r| r.is_empty() || r.starts_with(b"_")));
        // The `let` that binds the receiver itself (`let gaps = gaps(&plain);`) reads its source.
        let binds_receiver = raw
            .strip_prefix(b"let")
            .map(<[u8]>::trim_ascii_start)
            .is_some_and(|r| r.starts_with(receiver.as_bytes()) && !r.get(receiver.len()).copied().is_some_and(is_ident));
        let shared = head.ends_with(b"&") && !head.ends_with(b"&&") && (assertion || binds_receiver);
        let getter = rest
            .strip_prefix(name)
            .and_then(|r| r.strip_prefix('.'))
            .and_then(|r| r.split_once('('))
            .is_some_and(|(method, _)| plain_local(method) && (matches!(method, "len" | "is_empty") || method.ends_with("_count")));
        let read = rest.strip_prefix(receiver).is_some_and(|tail| {
            tail.is_empty()
                || tail.starts_with([')', ']', '}', ','])
                || [".iter()", ".len()", ".is_empty()", ".first()", ".last()", ".get(", ".contains("].iter().any(|method| tail.starts_with(method))
        });
        // A read of the receiver bound to another local or passed to a call may hand out an alias;
        // a count or emptiness getter returns a plain value.
        let read_only = assertion || binds_receiver || body_level_statement(body, at);
        !(getter || (read && read_only) || shared)
    })
}

/// The plain local of a call with one argument, `f(&x)` or `f(x)`.
fn single_local_arg(call: &str) -> Option<&str> {
    let open = call.find('(')?;
    let head = &call[..open];
    if head.is_empty() || !head.bytes().all(|c| is_ident(c) || c == b':') || matching(call.as_bytes(), open) != Some(call.len() - 1) {
        return None;
    }
    let arg = &call[open + 1..call.len() - 1];
    let arg = arg.strip_prefix('&').unwrap_or(arg);
    plain_local(arg).then_some(arg)
}

/// Whether `receiver` calls a function of the file whose body lists every row of a non-empty
/// constant table of the file (`const TABLE: [T; 3]`, `TABLE.iter()…`) without filtering it: the
/// call gives at least one row whatever state the test builds. A filter, even one on plain values,
/// may drop every row, so it leaves the function out.
fn fixed_table_call(receiver: &str, test_body: &[u8], sizes: &Sizes) -> bool {
    let r = array_receiver(receiver);
    let Some(open) = r.find('(') else { return false };
    let name = &r[..open];
    if !plain_local(name)
        || matching(r.as_bytes(), open) != Some(r.len() - 1)
        || let_binds(test_body, name.as_bytes())
        || binds_parameter(test_body, name.as_bytes())
    {
        return false;
    }
    let file = sizes.file;
    let defs: Vec<usize> = words(file, name.as_bytes(), 0, file.len())
        .into_iter()
        .filter(|&at| {
            let head = file[..at].trim_ascii_end();
            head.ends_with(b"fn") && !(head.len() > 2 && is_ident(head[head.len() - 3]))
        })
        .collect();
    // Functions of one name in several modules: the call may reach any of them, so every one has
    // to list the table.
    if defs.is_empty() {
        return false;
    }
    defs.into_iter().all(|at| {
        let head = file[..at].trim_ascii_end();
        let Some((_, _, body_open, body_close)) = item_at(file, head.len() - 2) else { return false };
        let params_open = skip_ws(file, at + name.len());
        let Some(params_close) = (file.get(params_open) == Some(&b'(')).then(|| matching(file, params_open)).flatten() else { return false };
        let signature = norm(&file[params_close + 1..body_open]);
        let return_type = signature.strip_prefix("->").unwrap_or("");
        let body = norm(&file[body_open + 1..body_close]);
        let table_end = body.bytes().take_while(|&c| is_ident(c) || c == b':').count();
        let table = &body[..table_end];
        let screaming = !table.is_empty() && table.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_');
        // A parameter of the same name (`fn rows(TABLE: &[u8])`) is what the body reads.
        let binds_table =
            split_args(file, params_open + 1, params_close).into_iter().any(|(from, to)| pattern_binds(file, table.as_bytes(), from, to));
        if !screaming
            || binds_table
            || item_len(table, sizes) == 0
            || !(body[table_end..].starts_with(".iter()") || body[table_end..].starts_with(".into_iter()"))
        {
            return false;
        }
        // The body is the chain alone, of steps that keep every row.
        let mut at = table_end;
        while at < body.len() {
            let Some(rest) = body[at..].strip_prefix('.') else { return false };
            let method_len = rest.bytes().take_while(|&c| is_ident(c)).count();
            let method = &rest[..method_len];
            let mut open = at + 1 + method_len;
            let mut target = None;
            if method == "collect" && body[open..].starts_with("::<") {
                let Some(close) = body[open..].find(">(") else { return false };
                target = Some(&body[open + 3..open + close]);
                open += close + 1;
            }
            let Some(close) = (body.as_bytes().get(open) == Some(&b'(')).then(|| matching(body.as_bytes(), open)).flatten() else { return false };
            match method {
                "iter" | "into_iter" | "map" | "copied" | "cloned" | "enumerate" | "rev" => {}
                "collect" => {
                    if !known_collection(target.unwrap_or(if close + 1 == body.len() { return_type } else { "" })) {
                        return false;
                    }
                }
                _ => return false,
            }
            at = close + 1;
        }
        true
    })
}

/// Whether a `let` pattern in masked `body` contains `name` as a whole word.
fn let_binds(body: &[u8], name: &[u8]) -> bool {
    words(body, b"let", 0, body.len()).into_iter().any(|at| {
        let start = at + 3;
        let mut end = start;
        while end < body.len() {
            if matches!(body[end], b'=' | b';')
                || (body[end..].starts_with(b"else") && !is_ident(body[end - 1]) && !body.get(end + 4).copied().is_some_and(is_ident))
            {
                break;
            }
            end = if matches!(body[end], b'(' | b'[' | b'{') { matching(body, end).map_or(body.len(), |close| close + 1) } else { end + 1 };
        }
        pattern_binds(body, name, start, end)
    })
}

/// Whether every boolean operand is a whole negation or `!=` comparison joined only by `&&`.
fn not_equal_conjunction(body: &str) -> bool {
    if body.starts_with('(') && matching(body.as_bytes(), 0) == Some(body.len() - 1) {
        return not_equal_conjunction(&body[1..body.len() - 1]);
    }
    if let Some(at) = boolean_split(body) {
        return body[at..].starts_with("&&") && not_equal_conjunction(&body[..at]) && not_equal_conjunction(&body[at + 2..]);
    }
    if whole_negation(body) {
        return true;
    }
    let (mut at, mut comparisons) = (0, 0);
    let b = body.as_bytes();
    while at < b.len() {
        if b[at..].starts_with(b"!=") {
            comparisons += 1;
            at += 2;
        } else if matches!(b[at], b'=' | b'<' | b'>' | b'&' | b'|') {
            return false;
        } else if matches!(b[at], b'(' | b'[' | b'{') {
            let Some(close) = matching(b, at) else { return false };
            at = close + 1;
        } else {
            at += 1;
        }
    }
    comparisons == 1
}

/// Whether `!` negates the whole operand rather than one side of a binary expression.
fn whole_negation(body: &str) -> bool {
    let Some(rest) = body.strip_prefix('!') else { return false };
    let rest = rest.trim_start_matches(['!', '*', '&']);
    let b = rest.as_bytes();
    let mut at = 0;
    while at < b.len() {
        if matches!(b[at], b'=' | b'<' | b'>' | b'&' | b'|' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^') {
            return false;
        }
        at = if matches!(b[at], b'(' | b'[' | b'{') {
            let Some(close) = matching(b, at) else { return false };
            close + 1
        } else {
            at + 1
        };
    }
    !rest.is_empty()
}

/// The fewest items the test shows `receiver` (the text before `.all(`, without its iterator
/// method) to have: a non-empty array literal, a plain local bound to one or to a sized
/// initializer ([`expr_len`]) or filled by a loop ([`loop_fill_len`]), a plain local an earlier
/// equality assertion compares with a non-empty literal, or a field the file declares as an
/// array of a positive length. 0 when the test does not show it.
fn least_items(receiver: &str, body: &[u8], sizes: &Sizes) -> usize {
    let literal = array_literal_len(receiver, sizes).unwrap_or(0);
    let derived = derived_locals(receiver, body).iter().map(|(d, from)| equal_len(d, body, sizes, Some(*from))).max().unwrap_or(0);
    literal
        .max(bound_len(receiver, body, sizes))
        .max(equal_len(receiver, body, sizes, None))
        .max(derived)
        .max(field_len(receiver, sizes))
        .max(if binds(body, array_receiver(receiver).as_bytes()) { 0 } else { item_len(receiver, sizes) })
}

/// Whether `body` has a `let` binding of `name`.
fn binds(body: &[u8], name: &[u8]) -> bool {
    words(body, b"let", 0, body.len()).into_iter().any(|at| {
        let mut start = skip_ws(body, at + 3);
        if body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace) {
            start = skip_ws(body, start + 3);
        }
        body[start..].starts_with(name) && !body.get(start + name.len()).copied().is_some_and(is_ident)
    })
}

/// Methods that give at least one item for each distinct item they are given, and none from none,
/// with `collect` restricted to known collection targets.
const KEEPING: &[&str] = &["map", "iter", "into_iter", "cloned", "copied", "enumerate", "rev", "collect", "to_vec", "to_owned", "clone"];

/// Whether a normalized type names a collection that keeps an item of a non-empty iterator.
fn known_collection(ty: &str) -> bool {
    let (name, args) = ty.split_once('<').map_or((ty, None), |(name, args)| (name, args.strip_suffix('>')));
    match name {
        "Vec" | "std::vec::Vec" | "String" | "std::string::String" => true,
        "Box" | "std::boxed::Box" => args.is_some_and(|args| {
            args.starts_with('[') && matching(args.as_bytes(), 0) == Some(args.len() - 1) && !has_top_level(&args.as_bytes()[1..args.len() - 1], b';')
        }),
        _ => matches!(
            name.strip_prefix("std::collections::").unwrap_or(name),
            "VecDeque" | "HashSet" | "BTreeSet" | "HashMap" | "BTreeMap" | "BinaryHeap" | "LinkedList"
        ),
    }
}

/// `operand` (masked, whitespace-free) without trailing calls of [`KEEPING`] methods: the
/// collection a compared or bound value was built from. Only the final call may use an
/// inferred `collect` target, when the caller knows it is a collection.
fn keeping_base(operand: &str, inferred_collect: bool) -> &str {
    let mut op = operand;
    while op.ends_with(')') {
        let b = op.as_bytes();
        let mut depth = 0usize;
        let Some(open) = (0..b.len()).rev().find(|&i| {
            match b[i] {
                b')' | b']' | b'}' => depth += 1,
                b'(' | b'[' | b'{' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0
        }) else {
            break;
        };
        let mut head = &op[..open];
        let mut target = None;
        if head.ends_with('>') {
            let Some(turbofish) = head.rfind("::<") else { break };
            target = Some(&head[turbofish + 3..head.len() - 1]);
            head = &head[..turbofish];
        }
        let Some((rest, method)) = head.rsplit_once('.') else { break };
        if !KEEPING.contains(&method) || (method == "collect" && !target.map_or(inferred_collect && op.len() == operand.len(), known_collection)) {
            break;
        }
        op = rest;
    }
    op
}

/// Plain locals of the test bound (`let name = …;`, latest binding) to `receiver` through
/// [`KEEPING`] methods only, so they have no more distinct items than it, when no later code may
/// shrink or replace `receiver` ([`may_shrink`]), paired with the end of each binding.
fn derived_locals(receiver: &str, body: &[u8]) -> Vec<(String, usize)> {
    let name = array_receiver(receiver);
    if !plain_local(name) {
        return vec![];
    }
    let mut latest: HashMap<String, (bool, usize)> = HashMap::new();
    for at in words(body, b"let", 0, body.len()) {
        let mut start = skip_ws(body, at + 3);
        if body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace) {
            start = skip_ws(body, start + 3);
        }
        let end = start + body[start..].iter().copied().take_while(|&c| is_ident(c)).count();
        if end == start || body[start].is_ascii_digit() {
            continue;
        }
        let stop = statement_end(body, end);
        let stmt = norm(&body[end..stop]);
        let (annotation, from) = stmt.split_once('=').unwrap_or(("", ""));
        let inferred_collect = annotation.strip_prefix(':').is_some_and(known_collection);
        let base = keeping_base(from, inferred_collect);
        let derived = base != from && collection_operand(base) == name && !may_shrink(body, name.as_bytes(), stop);
        latest.insert(String::from_utf8_lossy(&body[start..end]).into_owned(), (derived, stop));
    }
    latest.into_iter().filter(|&(_, (derived, _))| derived).map(|(n, (_, stop))| (n, stop)).collect()
}

/// The length a `const` or `static` item of the file declares for a plain name
/// (`const NAME: [T; N]`), taking the smallest length across all declarations of that name,
/// or 0 when any declaration has an unknown or non-array type.
fn item_len(receiver: &str, sizes: &Sizes) -> usize {
    let name = array_receiver(receiver);
    if !plain_local(name) {
        return 0;
    }
    let file = sizes.file;
    let mut len = None;
    for at in words(file, name.as_bytes(), 0, file.len()) {
        let before = file[..at].trim_ascii_end();
        let before = before.strip_suffix(b"mut").map_or(before, |b| b.trim_ascii_end());
        let keyword = |w: &[u8]| before.ends_with(w) && !before.len().checked_sub(w.len() + 1).is_some_and(|j| is_ident(before[j]));
        if !keyword(b"const") && !keyword(b"static") {
            continue;
        }
        let colon = skip_ws(file, at + name.len());
        let ty = skip_ws(file, colon + 1);
        if file.get(colon) != Some(&b':') || file.get(ty) != Some(&b'[') {
            return 0;
        }
        let Some(close) = matching(file, ty) else { return 0 };
        let count = repeat_count(&file[ty + 1..close], sizes).unwrap_or(0);
        len = Some(len.map_or(count, |n: usize| n.min(count)));
    }
    len.unwrap_or(0)
}

/// The receiver without its iterator method and the items it needs for `.all(…)` to see one:
/// `.windows(k)`, `.chunks_exact(k)` and the full chunks of `.as_chunks::<k>()` need `k`,
/// anything else one. An unknown `k` needs more
/// than any collection has.
fn receiver_need<'a>(receiver: &'a str, sizes: &Sizes) -> (&'a str, usize) {
    let r = array_receiver(receiver);
    // The full chunks of `.as_chunks::<k>()` (`.0`) and `.as_rchunks::<k>()` (`.1`) need `k`.
    for (method, chunks) in [(".as_chunks::<", ">().0"), (".as_rchunks::<", ">().1")] {
        let Some(head) = r.strip_suffix(chunks) else { continue };
        let Some(at) = head.rfind(method) else { continue };
        let need = sizes.count(&head[at + method.len()..]).filter(|&k| k > 0).unwrap_or(usize::MAX);
        return (array_receiver(&r[..at]), need);
    }
    for (method, exact) in [(".windows(", true), (".chunks_exact(", true), (".chunks(", false)] {
        let Some(at) = r.rfind(method) else { continue };
        let open = at + method.len() - 1;
        if matching(r.as_bytes(), open) != Some(r.len() - 1) {
            continue;
        }
        let need = match sizes.count(&r[open + 1..r.len() - 1]) {
            Some(k) if k > 0 => {
                if exact {
                    k
                } else {
                    1
                }
            }
            _ => usize::MAX,
        };
        return (array_receiver(&r[..at]), need);
    }
    (r, 1)
}

/// The length of the non-empty literal an equality assertion at the level of the test body compares
/// this plain local receiver with, or 0. For a derived local, its binding must reach the assertion
/// unchanged.
fn equal_len(receiver: &str, body: &[u8], sizes: &Sizes, binding: Option<usize>) -> usize {
    let name = array_receiver(receiver);
    if !plain_local(name) {
        return 0;
    }
    let lens = macro_calls(body, 0, body.len()).into_iter().filter_map(|a| {
        // Only an assertion that always runs, not one under an `if` or in a closure, pins the length.
        if !["assert_eq", "debug_assert_eq", "prop_assert_eq"].contains(&a.name.as_str()) || !body_level_statement(body, a.at) {
            return None;
        }
        let &(lf, lt) = a.args.first()?;
        let &(rf, rt) = a.args.get(1)?;
        if binding.is_some_and(|from| lf < from || may_change(&body[..lf], name.as_bytes(), from, false)) {
            return None;
        }
        let end = a.args.last().map_or(rt, |&(_, to)| to);
        if may_shrink(body, name.as_bytes(), end) {
            return None;
        }
        let (left, right) = (norm(&body[lf..lt]), norm(&body[rf..rt]));
        if collection_operand(keeping_base(&left, true)) == name {
            Some(literal_len(&right, sizes))
        } else if collection_operand(keeping_base(&right, true)) == name {
            Some(literal_len(&left, sizes))
        } else {
            None
        }
    });
    lens.max().unwrap_or(0)
}

/// Whether `name` is a plain local name: an identifier that does not start with a digit.
fn plain_local(name: &str) -> bool {
    !name.is_empty() && !name.as_bytes()[0].is_ascii_digit() && name.bytes().all(is_ident)
}

/// Whether `c` is a byte of a name, non-ASCII letters (`数`) included: their UTF-8 bytes are all
/// 0x80 or above.
fn name_byte(c: u8) -> bool {
    is_ident(c) || c >= 0x80
}

/// [`plain_local`], with non-ASCII letters allowed ([`name_byte`]).
fn local_name(name: &str) -> bool {
    !name.is_empty() && !name.as_bytes()[0].is_ascii_digit() && name.bytes().all(name_byte)
}

/// Removes one borrow and a slice view from a compared operand.
fn collection_operand(operand: &str) -> &str {
    let operand = operand.strip_prefix('&').unwrap_or(operand);
    operand.strip_suffix(".as_slice()").or_else(|| operand.strip_suffix("[..]")).unwrap_or(operand)
}

/// The length of an operand that is wholly an array literal or `vec![…]`, else 0.
fn literal_len(operand: &str, sizes: &Sizes) -> usize {
    let b = operand.strip_prefix("vec!").unwrap_or(operand).as_bytes();
    if b.first() == Some(&b'[') && matching(b, 0) == Some(b.len() - 1) { array_len(&b[1..b.len() - 1], sizes) } else { 0 }
}

/// The length of a call's arguments in `rest`, the text after its `(`: up to its closing bracket.
fn arg_end(rest: &str) -> usize {
    let mut depth = 0i32;
    rest.bytes()
        .position(|c| {
            depth += match c {
                b'(' | b'[' | b'{' => 1,
                b')' | b']' | b'}' => -1,
                _ => 0,
            };
            depth < 0
        })
        .unwrap_or(rest.len())
}

/// The length of the array literal `receiver` (the text before `.all(`) ends with, through
/// `.iter()` or `.into_iter()`, or `None` when it does not end with one.
fn array_literal_len(receiver: &str, sizes: &Sizes) -> Option<usize> {
    let r = array_receiver(receiver);
    let b = r.as_bytes();
    if b.last() != Some(&b']') {
        return None;
    }
    let mut depth = 0usize;
    for (j, &c) in b.iter().enumerate().rev() {
        match c {
            b']' => depth += 1,
            b'[' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let literal = !j.checked_sub(1).and_then(|k| b.get(k)).is_some_and(|&p| is_ident(p) || matches!(p, b')' | b']' | b'.'));
                    return literal.then(|| array_len(&b[j + 1..b.len() - 1], sizes));
                }
            }
            _ => {}
        }
    }
    None
}

/// Removes the iterator method from an array receiver.
fn array_receiver(receiver: &str) -> &str {
    receiver.strip_suffix(".iter()").or_else(|| receiver.strip_suffix(".into_iter()")).unwrap_or(receiver)
}

/// The fewest items a plain local receiver has after its latest preceding binding still in scope: from the
/// binding ([`array_binding`]) or a loop that fills it ([`loop_fill_len`]), and 0 when a later
/// statement may shrink or replace it ([`may_shrink`]).
fn bound_len(receiver: &str, body: &[u8], sizes: &Sizes) -> usize {
    let name = array_receiver(receiver);
    if !plain_local(name) {
        return 0;
    }
    let name = name.as_bytes();
    let mut in_scope = words(body, b"let", 0, body.len()).into_iter().rev().filter(|&at| open_at_end(body, at));
    let Some((len, end)) = in_scope.find_map(|at| array_binding(body, at, name, sizes)) else {
        return 0;
    };
    if may_shrink(body, name, end) {
        return 0;
    }
    len.max(loop_fill_len(body, name, end, sizes))
}

/// Whether the block holding offset `at` of `body` is still open at the end of `body`: a binding
/// there is still in scope.
fn open_at_end(body: &[u8], at: usize) -> bool {
    let mut depth = 0usize;
    for &c in &body[at..] {
        match c {
            b'{' => depth += 1,
            b'}' if depth == 0 => return false,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    true
}

/// For a `let` at `at` that binds `name` (allowing `mut`): the fewest items its array type
/// annotation gives (which decides when there is one), else its initializer gives ([`expr_len`]),
/// and where the statement ends. `None` for a binding of another name.
fn array_binding(body: &[u8], at: usize, name: &[u8], sizes: &Sizes) -> Option<(usize, usize)> {
    let mut at = skip_ws(body, at + 3);
    if body[at..].starts_with(b"mut") && body.get(at + 3).is_some_and(u8::is_ascii_whitespace) {
        at = skip_ws(body, at + 3);
    }
    let end = at + body[at..].iter().copied().take_while(|&c| is_ident(c)).count();
    if &body[at..end] != name {
        return None;
    }
    let stop = statement_end(body, end);
    let stmt = &body[end..stop];
    let eq = (0..stmt.len()).find(|&i| {
        stmt[i] == b'='
            && !matches!(stmt.get(i + 1), Some(b'=' | b'>'))
            && !matches!(i.checked_sub(1).map(|j| stmt[j]), Some(b'=' | b'!' | b'<' | b'>'))
    });
    let (annotation, init) = match eq {
        Some(eq) => (&stmt[..eq], Some(&stmt[eq + 1..])),
        None => (stmt, None),
    };
    let annotation = norm(annotation);
    if let Some(ty) = annotation.strip_prefix(':')
        && ty.starts_with('[')
        && matching(ty.as_bytes(), 0) == Some(ty.len() - 1)
    {
        return Some((repeat_count(&ty.as_bytes()[1..ty.len() - 1], sizes).unwrap_or(0), stop));
    }
    Some((init.map_or(0, |init| expr_len(&norm(init), sizes, annotation.strip_prefix(':').unwrap_or(""))), stop))
}

/// The index of the `;` that ends the statement starting at `from`, outside brackets, or the
/// end of `body`.
fn statement_end(body: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < body.len() {
        match body[at] {
            b';' => return at,
            b'(' | b'[' | b'{' => match matching(body, at) {
                Some(close) => at = close + 1,
                None => return body.len(),
            },
            _ => at += 1,
        }
    }
    body.len()
}

/// The fewest items a (masked, whitespace-free) expression yields: an array literal or `vec![…]`,
/// a literal range, either followed only by methods that keep at least one item of a non-empty
/// input (`map`, `iter`, `into_iter`, `cloned`, `copied`, `enumerate`, `rev`, `chain`, `to_vec`,
/// `to_owned`, `clone`, and `collect` into a known collection or `step_by`, after which at least
/// one is known). Only a final `collect` without a turbofish can use the binding's type. 0 for
/// anything else.
fn expr_len(e: &str, sizes: &Sizes, binding_type: &str) -> usize {
    let e = e.strip_prefix("vec!").unwrap_or(e);
    let b = e.as_bytes();
    let (mut n, mut rest) = match b.first() {
        Some(b'[') => {
            let Some(close) = matching(b, 0) else { return 0 };
            (array_len(&b[1..close], sizes), &e[close + 1..])
        }
        Some(b'(') => {
            let Some(close) = matching(b, 0) else { return 0 };
            (range_len(&e[1..close], sizes), &e[close + 1..])
        }
        _ => return range_len(e, sizes),
    };
    while !rest.is_empty() {
        let Some(tail) = rest.strip_prefix('.') else { return 0 };
        let end = tail.bytes().take_while(|&c| is_ident(c)).count();
        let method = &tail[..end];
        let mut open = end;
        if tail[open..].starts_with("::<") {
            let mut depth = 0usize;
            let Some(close) = tail[open + 2..].bytes().position(|c| {
                depth = match c {
                    b'<' => depth + 1,
                    b'>' => depth.saturating_sub(1),
                    _ => depth,
                };
                depth == 0
            }) else {
                return 0;
            };
            open += 2 + close + 1;
        }
        if tail.as_bytes().get(open) != Some(&b'(') {
            return 0;
        }
        let Some(close) = matching(tail.as_bytes(), open) else { return 0 };
        match method {
            "map" | "iter" | "into_iter" | "cloned" | "copied" | "enumerate" | "rev" | "chain" | "to_vec" | "to_owned" | "clone" => {}
            "collect" => {
                let target = if open > end {
                    &tail[end + 3..open - 1]
                } else if close + 1 == tail.len() {
                    binding_type
                } else {
                    ""
                };
                if !known_collection(target) {
                    return 0;
                }
                n = n.min(1);
            }
            "step_by" => n = n.min(1),
            _ => return 0,
        }
        rest = &tail[close + 1..];
    }
    n
}

/// The number of items in a range of integer literals or constants (`a..b`, `a..=b`); 0 for
/// anything else, an open range included.
fn range_len(e: &str, sizes: &Sizes) -> usize {
    let (lo, hi, inclusive) = match e.split_once("..=") {
        Some((lo, hi)) => (lo, hi, true),
        None => match e.split_once("..") {
            Some((lo, hi)) => (lo, hi, false),
            None => return 0,
        },
    };
    let value = |t: &str| match t.strip_prefix('-') {
        Some(t) => sizes.count(t).and_then(|v| i128::try_from(v).ok()).map(|v| -v),
        None => sizes.count(t).and_then(|v| i128::try_from(v).ok()),
    };
    let (Some(lo), Some(hi)) = (value(lo), value(hi)) else { return 0 };
    let len = hi - lo + i128::from(inclusive);
    usize::try_from(len).unwrap_or(0)
}

/// The number of items in an array literal's masked contents: the count of a repetition, or the
/// elements of a list.
fn array_len(contents: &[u8], sizes: &Sizes) -> usize {
    if let Some(count) = repeat_count(contents, sizes) {
        return count;
    }
    if has_top_level(contents, b';') {
        return 0;
    }
    split_args(contents, 0, contents.len()).len()
}

/// The count of a repetition `[x; N]` (a literal or a `const` of the file), from its masked
/// contents; `None` when they are not a repetition, `Some(0)` when the count is not known.
fn repeat_count(contents: &[u8], sizes: &Sizes) -> Option<usize> {
    let mut at = 0;
    while at < contents.len() {
        match contents[at] {
            b';' => return Some(sizes.count(&norm(&contents[at + 1..])).unwrap_or(0)),
            b'(' | b'[' | b'{' => at = matching(contents, at)? + 1,
            _ => at += 1,
        }
    }
    None
}

/// Whether the text inside parentheses is a tuple: a comma outside brackets, after the parameter
/// list of a leading closure (`|a, b| …`).
fn tuple_parts(inner: &[u8]) -> bool {
    let mut at = skip_ws(inner, 0);
    for keyword in [&b"async"[..], b"move"] {
        if inner[at..].starts_with(keyword) && !inner.get(at + keyword.len()).copied().is_some_and(is_ident) {
            at = skip_ws(inner, at + keyword.len());
        }
    }
    if inner[at..].starts_with(b"||") {
        at += 2;
    } else if inner.get(at) == Some(&b'|') {
        at = find(inner, b"|", at + 1).map_or(inner.len(), |p| p + 1);
    }
    has_top_level(&inner[at..], b',')
}

/// Whether `c` occurs in `b` outside brackets.
fn has_top_level(b: &[u8], c: u8) -> bool {
    let mut at = 0;
    while at < b.len() {
        match b[at] {
            x if x == c => return true,
            b'(' | b'[' | b'{' => match matching(b, at) {
                Some(close) => at = close + 1,
                None => return true,
            },
            _ => at += 1,
        }
    }
    false
}

/// The fewest items a `for` loop after `from`, in the same block, adds to `name`: a loop over a
/// sized source ([`expr_len`]) whose own block (not a nested one) pushes or inserts into `name`
/// on every pass, with no `break`, `continue`, `return` or `?` in the loop. 0 when there is none.
fn loop_fill_len(body: &[u8], name: &[u8], from: usize, sizes: &Sizes) -> usize {
    let mut best = 0;
    for at in words(body, b"for", from, body.len()) {
        if block_depth(&body[from..at]) != Some(0) {
            continue;
        }
        let Some(&in_at) = words(body, b"in", at + 3, body.len()).first() else { continue };
        let Some(open) = (in_at + 2..body.len()).find(|&i| body[i] == b'{' && !has_open_bracket(&body[in_at + 2..i])) else { continue };
        let Some(close) = matching(body, open) else { continue };
        let source = expr_len(&norm(&body[in_at + 2..open]), sizes, "");
        let block = &body[open + 1..close];
        let exits = [&b"break"[..], b"continue", b"return"].iter().any(|w| !words(block, w, 0, block.len()).is_empty()) || contains(block, b"?");
        if source == 0 || exits {
            continue;
        }
        let pushes = words(block, name, 0, block.len()).into_iter().any(|p| {
            let before = block[..p].trim_ascii_end();
            let statement = matches!(before.last(), None | Some(b';' | b'{' | b'}'));
            let call = norm(&block[p + name.len()..block.len().min(p + name.len() + 16)]);
            statement && block_depth(&block[..p]) == Some(0) && [".push(", ".push_back(", ".insert("].iter().any(|m| call.starts_with(m))
        });
        if pushes {
            best = best.max(source);
        }
    }
    best
}

/// The brace depth at the end of `b`, or `None` when it closes a block it did not open.
fn block_depth(b: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    for &c in b {
        match c {
            b'{' => depth += 1,
            b'}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    Some(depth)
}

/// Whether `b` leaves a `(` or `[` open.
fn has_open_bracket(b: &[u8]) -> bool {
    let mut depth = 0i32;
    for &c in b {
        match c {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ => {}
        }
    }
    depth > 0
}

/// Whether code after `from` may remove items from `name` or replace it.
fn may_shrink(body: &[u8], name: &[u8], from: usize) -> bool {
    may_change(body, name, from, true)
}

/// Whether code after `from` may change the item count of `name`: an unknown method call,
/// an assignment, a `&mut` borrow, or passing it to a call when it holds a `&mut` reference.
/// Growth is harmless only for the source collection.
fn may_change(body: &[u8], name: &[u8], from: usize, allow_growth: bool) -> bool {
    const PRESERVING: &[&str] = &[
        "iter",
        "iter_mut",
        "into_iter",
        "len",
        "is_empty",
        "contains",
        "get",
        "get_mut",
        "first",
        "last",
        "first_mut",
        "last_mut",
        "as_slice",
        "as_ref",
        "clone",
        "to_vec",
        "to_owned",
        "windows",
        "chunks",
        "chunks_exact",
        "as_chunks",
        "as_rchunks",
        "sort",
        "sort_by",
        "sort_by_key",
        "sort_unstable",
        "sort_unstable_by",
        "sort_unstable_by_key",
        "reverse",
        "binary_search",
        "binary_search_by",
        "binary_search_by_key",
        "starts_with",
        "ends_with",
        "map",
        "concat",
        "join",
        "keys",
        "values",
    ];
    const ADDING: &[&str] = &["push", "push_back", "push_front", "insert", "extend"];
    let local = std::str::from_utf8(name).is_ok_and(plain_local);
    let mut_ref = binds_mut_ref(body, name);
    words(body, name, from, body.len()).into_iter().any(|p| {
        let prefix = body[..p].trim_ascii_end();
        if local && field_or_path(prefix) {
            return false;
        }
        let after = &body[skip_ws(body, p + name.len())..];
        let before = body[from..p].trim_ascii_end();
        let borrowed = before.strip_suffix(b"mut").is_some_and(|b| b.trim_ascii_end().ends_with(b"&"));
        let mut start = p;
        let mut end = skip_ws(body, p + name.len());
        while let Some(open) = enclosing_open(body, start) {
            let callee = body[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'>'));
            if body[open] != b'(' || callee || skip_ws(body, open + 1) != start || matching(body, open) != Some(end) {
                break;
            }
            start = open;
            end = skip_ws(body, end + 1);
        }
        let method_call = &body[end..];
        let plain_assign = |rest: &[u8]| rest.starts_with(b"=") && !rest.starts_with(b"==") && !rest.starts_with(b"=>");
        // A destructuring assignment (`(xs, _) = …`) replaces each local named as an element of
        // the tuple or array to the left of its `=`.
        let destructured = after.first().is_some_and(|c| matches!(c, b',' | b')' | b']')) && {
            let mut at = p;
            let mut target = false;
            while let Some(open) = enclosing_open(body, at) {
                let callee = body[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'>' | b'!'));
                let Some(close) = matching(body, open).filter(|_| matches!(body[open], b'(' | b'[') && !callee) else { break };
                if plain_assign(&body[skip_ws(body, close + 1)..]) {
                    target = true;
                    break;
                }
                at = open;
            }
            target
        };
        let assigned = plain_assign(method_call)
            || destructured
            || ["+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="].iter().any(|op| method_call.starts_with(op.as_bytes()));
        let called = if method_call.first() == Some(&b'.') {
            let start = skip_ws(method_call, 1);
            let end = start + method_call[start..].iter().copied().take_while(|&c| is_ident(c)).count();
            let rest = &method_call[skip_ws(method_call, end)..];
            let method = &method_call[start..end];
            (rest.starts_with(b"(") || rest.starts_with(b"::<"))
                && !PRESERVING.iter().any(|m| method == m.as_bytes())
                && !(allow_growth && ADDING.iter().any(|m| method == m.as_bytes()))
        } else {
            false
        };
        // A local that already holds a `&mut` reborrows it when passed to a function or method
        // (`std::mem::take(xs)`, `std::mem::take((xs))`), which can change it; a macro such as
        // `assert_eq!` only reads it. The grouped argument's outer bounds find the call.
        let outer_before = body[..start].trim_ascii_end();
        let passed = mut_ref
            && (outer_before.ends_with(b"(") || outer_before.ends_with(b","))
            && matches!(body.get(end), Some(b')' | b','))
            && enclosing_open(body, start).is_some_and(|open| {
                body[open] == b'(' && body[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'>'))
            });
        assigned || borrowed || called || passed
    })
}

/// Whether `body` has a `let` that binds `name` to a mutable reference (`let xs = &mut v;`,
/// `let xs: &mut Vec<u8> = …;`).
fn binds_mut_ref(body: &[u8], name: &[u8]) -> bool {
    words(body, b"let", 0, body.len()).into_iter().any(|at| {
        let mut start = skip_ws(body, at + 3);
        if body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace) {
            start = skip_ws(body, start + 3);
        }
        let end = start + name.len();
        if !body[start..].starts_with(name) || body.get(end).copied().is_some_and(is_ident) {
            return false;
        }
        let rest = norm(&body[end..statement_end(body, end)]);
        rest.starts_with("=&mut") || rest.starts_with(":&mut")
    })
}

/// The length of a field the file declares as an array of a positive length (`name: [T; N]`),
/// for a receiver `….name`. 0 when any other `name:` in the file may start a type: anything but
/// an array, a lowercase name that is not a path or a primitive type (a value in a struct
/// expression), or a literal.
fn field_len(receiver: &str, sizes: &Sizes) -> usize {
    let Some((owner, field)) = receiver.rsplit_once('.') else { return 0 };
    if owner.is_empty() || !plain_local(field) {
        return 0;
    }
    const PRIMITIVE: &[&str] = &[
        "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "bool", "char", "str", "dyn", "impl",
        "fn", "mut", "crate", "self", "super",
    ];
    let file = sizes.file;
    let mut least: Option<usize> = None;
    for at in words(file, field.as_bytes(), 0, file.len()) {
        let colon = skip_ws(file, at + field.len());
        if file.get(colon) != Some(&b':') || file.get(colon + 1) == Some(&b':') || at.checked_sub(1).is_some_and(|j| file[j] == b':') {
            continue;
        }
        let ty = skip_ws(file, colon + 1);
        let word_end = ty + file[ty..].iter().copied().take_while(|&c| is_ident(c)).count();
        let word = &file[ty..word_end];
        let value = match file.get(ty) {
            Some(b'[') => false,
            Some(c) if c.is_ascii_digit() || matches!(c, b'"' | b'\'' | b'-') => true,
            Some(c) if c.is_ascii_lowercase() || *c == b'_' => {
                let path = file[skip_ws(file, word_end)..].starts_with(b"::");
                !path && !PRIMITIVE.iter().any(|p| p.as_bytes() == word)
            }
            _ => return 0,
        };
        if value {
            continue;
        }
        let Some(close) = matching(file, ty) else { return 0 };
        match repeat_count(&file[ty + 1..close], sizes) {
            Some(n) if n > 0 => least = Some(least.map_or(n, |l| l.min(n))),
            Some(_) => return 0,
            None => {}
        }
    }
    least.unwrap_or(0)
}

/// What the rules know about collection sizes in one masked file: its `const` counts, read on first use.
struct Sizes<'a> {
    file: &'a [u8],
    consts: OnceCell<HashMap<String, usize>>,
    /// The file's source, and the offset in it of the test body that offsets are relative to.
    src: &'a [u8],
    open: usize,
    /// The condition being checked: where its masked, whitespace-free text starts in memory, that
    /// text, and its string literals' contents in order.
    cond: RefCell<(usize, String, Vec<Vec<u8>>)>,
}

impl Sizes<'_> {
    /// The contents of the string literals in `from..to` of the test body, in order.
    fn literals(&self, from: usize, to: usize) -> Vec<Vec<u8>> {
        literals_in(self.src, self.file, self.open + from, self.open + to)
    }

    /// The contents of the string literals of `r`, a slice of the condition being checked; `None`
    /// when `r` is not one.
    fn receiver_literals(&self, r: &str) -> Option<Vec<Vec<u8>>> {
        // A character literal's masked text (`''`) does not say which character it holds.
        (!r.contains("''")).then_some(())?;
        let cond = self.cond.borrow();
        let (base, masked, lits) = &*cond;
        let at = (r.as_ptr() as usize).checked_sub(*base).filter(|&at| at + r.len() <= masked.len())?;
        let first = masked.get(..at)?.matches('"').count() / 2;
        lits.get(first..first + r.matches('"').count() / 2).map(<[Vec<u8>]>::to_vec)
    }
    /// An unsigned integer literal (with `_` and an integer suffix allowed) or a `const` of the
    /// file whose value is one.
    fn count(&self, text: &str) -> Option<usize> {
        int_literal(text).or_else(|| self.consts.get_or_init(|| file_consts(self.file)).get(text).copied())
    }
}

/// The contents of the string literals in `from..to`, in order: the source between each pair of
/// quotes that the masked text `m` keeps.
fn literals_in(src: &[u8], m: &[u8], from: usize, to: usize) -> Vec<Vec<u8>> {
    let quotes: Vec<usize> = (from..to.min(m.len())).filter(|&i| m[i] == b'"').collect();
    quotes.as_chunks::<2>().0.iter().map(|&[open, close]| src[open + 1..close].to_vec()).collect()
}

fn int_literal(text: &str) -> Option<usize> {
    // A decimal literal, or a `0x`, `0o` or `0b` one, takes the same suffixes.
    let (radix, body) = [("0x", 16), ("0o", 8), ("0b", 2)]
        .into_iter()
        .find_map(|(prefix, radix)| text.strip_prefix(prefix).map(|rest| (radix, rest)))
        .unwrap_or((10, text));
    let digits = body.bytes().take_while(|c| char::from(*c).is_digit(radix) || *c == b'_').count();
    let suffix = &body[digits..];
    let suffixes = ["", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize"];
    let number = body[..digits].replace('_', "");
    if number.is_empty() || (radix == 10 && !text.as_bytes()[0].is_ascii_digit()) || !suffixes.contains(&suffix) {
        return None;
    }
    usize::from_str_radix(&number, radix).ok()
}

/// `const NAME: T = <integer literal>;` in a masked file. A name declared more than once with
/// different values, or with a value that is not a literal, is left out (its value is unknown).
fn file_consts(file: &[u8]) -> HashMap<String, usize> {
    // `None` for a name declared with a value that is not a literal or with different values.
    let mut out: HashMap<String, Option<usize>> = HashMap::new();
    for at in words(file, b"const", 0, file.len()) {
        let start = skip_ws(file, at + 5);
        let end = start + file[start..].iter().copied().take_while(|&c| is_ident(c)).count();
        if end == start || skip_ws(file, end) >= file.len() || file[skip_ws(file, end)] != b':' {
            continue;
        }
        let stop = statement_end(file, end);
        let stmt = norm(&file[end..stop]);
        let Some((_, value)) = stmt.split_once('=') else { continue };
        let value = int_literal(value);
        let name = String::from_utf8_lossy(&file[start..end]).into_owned();
        let slot = out.entry(name).or_insert(value);
        if *slot != value {
            *slot = None;
        }
    }
    out.into_iter().filter_map(|(name, value)| Some((name, value?))).collect()
}

/// A `let` of a plain name: the name, where the statement ends, and whether it binds an expression
/// that checks a size ([`SIZE_CHECKS`]).
struct Binding {
    name: Vec<u8>,
    end: usize,
    counts: bool,
    /// Whether the value is the count itself (`xs.len()`, `xs.iter().count()`), so a comparison
    /// with it gives a number of items, rather than an item or a flag (`xs.first()`).
    exact: bool,
    /// The local whose method the initializer calls (`xs` in `let n = xs.len()`).
    source: Option<Vec<u8>>,
    /// Where the block that holds the `let` closes, after which the name no longer refers to it.
    scope_end: usize,
    /// Where the initializer first names its source: code after that can change the source after
    /// its size is read (`let n = xs.len() + { xs.clear(); 0 };`).
    init: usize,
}

/// Every `let` of a plain name in `body`, in order.
fn bindings(body: &[u8]) -> Vec<Binding> {
    words(body, b"let", 0, body.len())
        .into_iter()
        .filter_map(|at| {
            let mut start = skip_ws(body, at + 3);
            if body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace) {
                start = skip_ws(body, start + 3);
            }
            let end = start + body[start..].iter().copied().take_while(|&c| is_ident(c)).count();
            if end == start || body[start].is_ascii_digit() {
                return None;
            }
            let stop = statement_end(body, end);
            let stmt = norm(&body[end..stop]);
            let init = stmt.split_once('=').map_or("", |(_, init)| init);
            let init_text = init;
            let counts = SIZE_CHECKS.iter().any(|g| init.contains(g));
            // Grouping parentheses are skipped: `(xs.len())` and `((xs).len())` read `xs`.
            let grouped = init.trim_start_matches('(');
            let ident = grouped.bytes().take_while(|&c| is_ident(c)).count();
            let opened = init.len() - grouped.len();
            let closed = grouped[ident..].bytes().take_while(|&c| c == b')').count();
            let source = (ident > 0 && closed <= opened && grouped[ident + closed..].starts_with('.')).then(|| grouped.as_bytes()[..ident].to_vec());
            let scope_end = enclosing_block(body, at).and_then(|(open, _)| matching(body, open)).unwrap_or(body.len());
            // Mutations are checked from just after the read of the source itself, so a view taken
            // for that read (`xs.as_mut_slice().len()`) does not count, but later code in the
            // initializer does.
            let eq = end + body[end..stop].iter().position(|&c| c == b'=').map_or(stop - end, |p| p + 1);
            let init = source.as_ref().and_then(|s| words(body, s, eq, stop).first().map(|p| p + s.len())).unwrap_or(stop);
            // A count produced by draining the source (`xs.drain(..).count()`) says how many items
            // were removed, not how many the source still holds.
            let first_method = {
                let mut at = init;
                while body.get(skip_ws(body, at)) == Some(&b')') {
                    at = skip_ws(body, at) + 1;
                }
                let dot = skip_ws(body, at);
                let name = skip_ws(body, dot + 1);
                let len = body[name.min(body.len())..].iter().take_while(|&&c| is_ident(c)).count();
                (body.get(dot) == Some(&b'.')).then(|| &body[name..name + len])
            };
            let drains = first_method.is_some_and(|m| {
                [
                    "drain",
                    "split_off",
                    "clear",
                    "truncate",
                    "retain",
                    "retain_mut",
                    "pop",
                    "pop_front",
                    "pop_back",
                    "remove",
                    "swap_remove",
                    "dedup",
                    "dedup_by",
                    "dedup_by_key",
                    "extract_if",
                ]
                .iter()
                .any(|d| m == d.as_bytes())
            });
            // A count through `by_ref()` (`xs.by_ref().count()`) consumes the source iterator; a
            // length read through it (`xs.by_ref().len()`) does not.
            let init_text = init_text.trim_end_matches(';');
            let consumes = first_method.is_some_and(|m| m == b"by_ref") && !(init_text.ends_with(".len()") || init_text.ends_with(".is_empty()"));
            let counts = counts && !drains && !consumes;
            let exact = init_text.ends_with(".len()") || init_text.ends_with(".count()");
            Some(Binding { name: body[start..end].to_vec(), end: stop, counts, exact, source, scope_end, init })
        })
        .collect()
}

/// The reads in `body[from..to]` (an assertion operand) of a local whose binding reaching that
/// point checks a size and was not assigned since, of a collection that no later code may shrink
/// or replace: the collection's name, the local's name, where it is read, and whether the local
/// holds the count itself ([`Binding::exact`]). The count guards only that collection, not every
/// `.all(…)` of the test.
fn counted_locals(body: &[u8], all: &[Binding], from: usize, to: usize) -> Vec<(String, String, usize, bool)> {
    let mut out = vec![];
    for b in all.iter().filter(|b| b.counts && b.name != b"_") {
        for p in words(body, &b.name, from, to) {
            let prefix = body[..p].trim_ascii_end();
            if field_or_path(prefix) {
                continue;
            }
            let reaching = all.iter().rfind(|o| o.name == b.name && o.end <= p && p < o.scope_end);
            // A count whose collection is unknown (`let n = { let n = xs.len(); xs.clear(); n };`)
            // cannot be shown to still hold.
            let source = reaching
                .filter(|r| r.counts && !may_shrink(&body[..p], &r.name, r.end))
                .and_then(|r| r.source.as_ref().filter(|s| !may_shrink(body, s, r.init)).map(|s| (String::from_utf8_lossy(s).into_owned(), r.exact)));
            if let Some((source, exact)) = source {
                out.push((source, String::from_utf8_lossy(&b.name).into_owned(), p, exact));
            }
        }
    }
    out
}

/// Whether an assertion's (masked, whitespace-free) condition only says that there is a value.
fn is_weak(cond: &str) -> bool {
    let cond = unparenthesized(cond);
    let (negated, expr) = match cond.strip_prefix('!') {
        Some(rest) => (true, unparenthesized(rest)),
        None => (false, cond),
    };
    let plain = |rest: &str| !["&&", "||", "==", "!=", "<", ">"].iter().any(|op| rest.contains(op));
    let suffix = |s: &str| expr.strip_suffix(s).is_some_and(plain);
    if negated {
        return suffix(".is_empty()");
    }
    suffix(".is_ok()") || suffix(".is_some()") || suffix(".len()>0") || suffix(".len()!=0") || suffix(".len()>=1")
}

/// `expr` without the balanced parentheses around all of it (`((a.is_ok()))` gives `a.is_ok()`).
fn unparenthesized(mut expr: &str) -> &str {
    while expr.starts_with('(') && matching(expr.as_bytes(), 0) == Some(expr.len() - 1) {
        expr = &expr[1..expr.len() - 1];
    }
    expr
}

fn only_weak(v: &View) -> Option<Hit> {
    let all_weak = v.asserts.iter().all(|a| PLAIN_ASSERTS.contains(&a.name.as_str()) && is_weak(&v.first_arg(a)));
    // Failure messages run only after an assertion has failed, so a check there does not count.
    let body = v.body_without_messages();
    let other = contains(&body, b"panic!") || rejects(&body);
    if v.asserts.is_empty() || !all_weak || other || v.delegates || v.should_panic {
        return None;
    }
    Some(v.whole(Rule::OnlyWeak, format!("its {} assertion(s) only check is_ok/is_some/non-empty", v.asserts.len())))
}

/// Methods that return the next value of something each time (`assert_ne!(it.next(), it.next())`
/// compares two items).
const ADVANCING: &[&str] =
    &["next", "next_back", "pop", "pop_front", "pop_back", "recv", "try_recv", "read_line", "take", "tick", "step", "advance", "now", "elapsed"];

fn self_compare(v: &View) -> Vec<Hit> {
    v.asserts
        .iter()
        .filter(|a| a.name.ends_with("_eq") || a.name.ends_with("_ne"))
        .filter_map(|a| {
            let right = *a.args.get(1)?;
            let (l, r) = (v.file.src_norm(*a.args.first()?), v.file.src_norm(right));
            let (l, r) = (l.trim_start_matches('&'), r.trim_start_matches('&'));
            let calls_with_args = l.replace("()", "").contains(['(', '!']);
            let advances = ADVANCING.iter().any(|m| l.contains(&format!(".{m}()")));
            (l == r && !l.is_empty() && !calls_with_args && !advances).then(|| {
                let mut h = v.hit(a.at, Rule::SelfCompare, format!("{}! compares `{l}` with itself", a.name));
                let end = right.0 + v.file.m[right.0..right.1].trim_ascii_end().len();
                h.last = v.file.lines.of(end.saturating_sub(1));
                h
            })
        })
        .collect()
}

fn exit_status_only(v: &View) -> Option<Hit> {
    let mut body = norm(&v.body_without_messages()).into_bytes();
    let runs = contains(&body, b"Command::new") || contains(&body, b".output()") || contains(&body, b".status()");
    strip_stream_configuration(&mut body);
    let reads =
        ["stdout", "stderr", "fs::read", "read_to_string", "from_slice", "from_str", "contains("].iter().any(|w| contains(&body, w.as_bytes()));
    let status_only = |a: &MacroCall| a.args.iter().take(guard_arg_count(&a.name)).any(|&(from, to)| status_condition(&norm(&v.file.m[from..to]), 0));
    if !runs || reads || v.asserts.is_empty() || !v.asserts.iter().all(status_only) || v.delegates {
        return None;
    }
    Some(v.whole(Rule::ExitStatusOnly, "runs a process and checks only its exit status".into()))
}

/// Whether a (whitespace-free) condition can pass on an exit status alone: one of its `||`
/// alternatives is made only of `&&` operands that read `.success()` or `.code()`, with each
/// parenthesized operand judged the same way. Conditions nested more than 64 levels deep are not
/// judged.
fn status_condition(c: &str, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    fn split<'a>(s: &'a str, op: &str) -> Vec<&'a str> {
        let mut parts = vec![];
        let mut start = 0;
        for at in top_level_at(s, op) {
            // An operator needs a left operand: `&&status` at an operand's start is a double borrow.
            let left = s.as_bytes()[start.min(at)..at].last().is_some_and(|c| !b"&|!=<>(,+-*/%^".contains(c));
            if at >= start && left {
                parts.push(&s[start..at]);
                start = at + op.len();
            }
        }
        parts.push(&s[start..]);
        parts
    }
    // A name, a path or a literal (`expected`, `true`, `Some(0)`, `-1`), which reads no other result.
    fn plain(s: &str) -> bool {
        let s = s.trim_start_matches(['&', '-']);
        let s = s.strip_prefix("Some(").and_then(|r| r.strip_suffix(')')).unwrap_or(s).trim_start_matches(['&', '-']);
        !s.is_empty() && s.bytes().all(|c| is_ident(c) || c >= 0x80 || c == b':')
    }
    let c = unparenthesized(c);
    split(c, "||").into_iter().any(|alternative| {
        split(alternative, "&&").into_iter().all(|operand| {
            if operand.starts_with('(') && matching(operand.as_bytes(), 0) == Some(operand.len() - 1) {
                return status_condition(operand, depth + 1);
            }
            // A comparison is a status check when one side is and the other is plain or a status
            // too: `status.code() == Some(0)`, but not `(status.success() && dest.exists()) == true`.
            let compared = top_level_at(operand, "==").into_iter().chain(top_level_at(operand, "!=")).min();
            if let Some(at) = compared {
                let (left, right) = (&operand[..at], &operand[at + 2..]);
                let status = |s: &str| !plain(s) && status_condition(s, depth + 1);
                return (status(left) && (plain(right) || status(right))) || (plain(left) && status(right));
            }
            operand.contains(".success()") || operand.contains(".code()")
        })
    })
}

/// Blanks the names of builder calls that set a process's streams (`.stdout(…)`, whatever the
/// argument) in whitespace-free text. Reads of the output fields (`out.stdout`) stay.
fn strip_stream_configuration(body: &mut [u8]) {
    for stream in ["stdout", "stderr", "stdin"] {
        for at in words(body, stream.as_bytes(), 0, body.len()) {
            if body[..at].ends_with(b".") && body[at + stream.len()..].starts_with(b"(") {
                blank(body, at, at + stream.len());
            }
        }
    }
}

fn no_assertion(v: &View) -> Option<Hit> {
    if v.checks || v.delegates || v.should_panic || v.diagnostic {
        return None;
    }
    Some(v.whole(Rule::NoAssertion, "no assertion and no asserting helper".into()))
}

/// Guards that mark a skip for a missing resource or another platform, or a test that runs itself
/// in a child process, matched case-sensitively on the guard without whitespace.
const SKIP_GUARDS: &[&str] = &[
    "in_own_process",
    "OWN_PROCESS",
    "_TEST_CHILD",
    "current_exe()",
    "skip_without_craft_fonts",
    "CRAFT_FONTS",
    "japanese_fonts",
    "craft_fonts",
    "env::var",
    "cfg!(",
    "target_os",
    "geteuid",
    "Command::new",
    "File::open",
    "fs::read",
    "read_dir(",
    ".exists()",
    "which(",
];

/// The same, matched without regard to case.
const SKIP_GUARDS_ANY_CASE: &[&str] = &[
    "installed_family",
    "kufi",
    "library/fonts",
    "default_font(",
    "arabic_face",
    "arabic_test_face",
    "devanagari_test_face",
    "joiner_test_faces",
    "mark_text(",
    "arabic_style",
    "has_family",
    "variable_font",
    "fontdb",
    ".face(",
    "covers(",
    "thai",
    "cjk",
    "corpus",
    "suite_dir",
    "json2_file",
    "read_fixture",
    "samples(",
    "pinned(",
    "platform()",
    "is_mac",
    "/system/library",
];

fn early_returns(v: &View) -> Vec<Hit> {
    let (m, t) = (&v.file.m, v.t);
    words(m, b"return", t.open, t.close)
        .into_iter()
        .filter_map(|at| {
            let end = bare_return_end(m, at + "return".len())?;
            let rest_empty = m[end..t.close].iter().all(|c| c.is_ascii_whitespace() || matches!(c, b';' | b'}'));
            if rest_empty || nested(m, t.open, at) || skip_guard(v.file, t.open, at, end) {
                return None;
            }
            Some(v.hit(at, Rule::EarlyReturn, "returns early on a value from the code under test".into()))
        })
        .collect()
}

/// The end of a bare `return` (`return;`, `return }`, `return Ok(());`) whose keyword ends at `i`.
fn bare_return_end(m: &[u8], i: usize) -> Option<usize> {
    let mut j = skip_ws(m, i);
    if m[j..].starts_with(b"Ok") {
        j += 2;
        for c in *b"(())" {
            j = skip_ws(m, j);
            if m.get(j) != Some(&c) {
                return None;
            }
            j += 1;
        }
        j = skip_ws(m, j);
    }
    match m.get(j)? {
        b';' => Some(j + 1),
        b'}' | b',' => Some(j),
        _ => None,
    }
}

/// Whether `pos` is inside a closure or a nested function in the body opened at `open`.
fn nested(m: &[u8], open: usize, pos: usize) -> bool {
    let mut stack: Vec<bool> = vec![];
    for i in open..pos {
        match m[i] {
            b'{' => stack.push(i > open && opens_closure_or_fn(m, open, i)),
            b'}' => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.contains(&true)
}

fn opens_closure_or_fn(m: &[u8], open: usize, brace: usize) -> bool {
    let from = brace.saturating_sub(160).max(open + 1);
    let head = &m[from..brace];
    let start = head.iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
    let head = String::from_utf8_lossy(&head[start..]).into_owned();
    let head = head.trim_end();
    let closure = head.ends_with('|') || head.rfind("->").is_some_and(|p| head[..p].trim_end().ends_with('|'));
    let block = head.strip_suffix("move").unwrap_or(head).trim_end();
    let future = block.ends_with("async") && !block[..block.len() - "async".len()].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    closure || future || !words(head.as_bytes(), b"fn", 0, head.len()).is_empty()
}

/// Whether the return at `at..end` is not a silent skip on a value: the block it ends asserts
/// first; a comment or a printed note from the start of its statement to the end of its line says
/// why it returns; or its guard skips for a resource, a platform or a child process.
fn skip_guard(file: &File, open: usize, at: usize, end: usize) -> bool {
    let m = &file.m;
    let block = m[open..at].iter().rposition(|&c| c == b'{').map_or(open, |p| p + open);
    let stmt = m[open..block].iter().rposition(|&c| c == b';' || c == b'}').map_or(open, |p| p + open);
    let line_end = find(m, b"\n", end).unwrap_or(m.len());
    let asserted = macro_calls(m, block, at).iter().any(|c| is_assert_macro(&c.name));
    let printed = macro_calls(m, stmt, at).iter().any(|c| c.name.ends_with("print") || c.name.ends_with("println"));
    let commented = (stmt..line_end).any(|i| file.src[i..].starts_with(b"//") && m[i] == b' ');
    if asserted || printed || commented {
        return true;
    }
    let guard = norm(&file.src[stmt..end]);
    let lower = guard.to_ascii_lowercase();
    let wide = &file.src[stmt.saturating_sub(250).max(open)..end];
    SKIP_GUARDS.iter().any(|g| guard.contains(g))
        || SKIP_GUARDS_ANY_CASE.iter().any(|g| lower.contains(g))
        || (lower.contains("fs::write(") && lower.contains(".is_err()"))
        || ["in_own_process", "OWN_PROCESS", "_TEST_CHILD", "current_exe()"].iter().any(|g| contains(wide, g.as_bytes()))
        || !words(wide, b"CHILD", 0, wide.len()).is_empty()
}

fn env_gates(v: &View, ctx: &Ctx) -> Vec<Hit> {
    let (m, src, t) = (&v.file.m, v.file.src, v.t);
    let mut out = vec![];
    for at in words(m, b"var", t.open, t.close).into_iter().chain(words(m, b"var_os", t.open, t.close)) {
        if !m[..at].ends_with(b"env::") {
            continue;
        }
        let Some((name, end)) = env_name(m, src, at) else { continue };
        if ctx.ci_env.contains(&name) || set_by_system(&name) {
            continue;
        }
        if !set_in_file(m, src, &name) {
            // The hit sits on `var`; its span reaches the name, which can be on a later line.
            let mut hit = v.hit(at, Rule::EnvGateUnset, format!("reads {name}, which no CI leg sets"));
            hit.last = v.file.lines.of(end);
            out.push(hit);
        }
    }
    out
}

/// Whether the file's code (masked `m`, outside comments and literals) sets `name`: `.env("NAME", …)`,
/// `set_var("NAME", …)`, or a constant `= "NAME";`. The name is read from the source.
fn set_in_file(m: &[u8], src: &[u8], name: &str) -> bool {
    let call = |word: &[u8], method: bool| {
        words(m, word, 0, m.len()).into_iter().any(|at| {
            let dot = m[..at].trim_ascii_end().ends_with(b".");
            (dot || !method) && env_name(m, src, at).is_some_and(|(n, _)| n == name)
        })
    };
    let constant = find_all(src, name.as_bytes()).any(|p| {
        let (open, close) = (p.wrapping_sub(1), p + name.len());
        let (Some(b'"'), Some(b'"')) = (m.get(open), m.get(close)) else { return false };
        m[..open].trim_ascii_end().ends_with(b"=") && m.get(skip_ws(m, close + 1)) == Some(&b';')
    });
    call(b"env", true) || call(b"set_var", false) || constant
}

/// Every start of `needle` in `hay`.
fn find_all<'a>(hay: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let mut from = 0;
    std::iter::from_fn(move || {
        let at = find(hay, needle, from)?;
        from = at + 1;
        Some(at)
    })
}

/// The literal name in `env::var("NAME")` whose `var` is at `at`, and the offset of its closing
/// quote.
fn env_name(m: &[u8], src: &[u8], at: usize) -> Option<(String, usize)> {
    let open = skip_ws(m, at + m[at..].iter().take_while(|&&c| is_ident(c)).count());
    if m.get(open) != Some(&b'(') {
        return None;
    }
    let quote = skip_ws(m, open + 1);
    if m.get(quote) != Some(&b'"') {
        return None;
    }
    let end = string_end(src, quote + 1).saturating_sub(1);
    let name = std::str::from_utf8(&src[quote + 1..end]).ok()?;
    (!name.is_empty() && name.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')).then(|| (name.to_owned(), end))
}

fn ignore_hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut out = vec![];
    for at in words(m, b"ignore", 0, m.len()) {
        // `#[ignore`, with whitespace allowed between the tokens.
        let Some(bracket) = m[..at].trim_ascii_end().len().checked_sub(1).filter(|&b| m[b] == b'[') else { continue };
        let Some(hash) = m[..bracket].trim_ascii_end().len().checked_sub(1).filter(|&h| m[h] == b'#') else { continue };
        let j = skip_ws(m, at + "ignore".len());
        let reason = match m.get(j) {
            Some(b'=') => {
                let q = skip_ws(m, j + 1);
                ignore_reason(&file.src[q..]).is_some_and(|body| body.iter().any(|c| !c.is_ascii_whitespace()))
            }
            _ => false,
        };
        if !reason {
            let test = file.tests.iter().find(|t| t.fn_at > at).map_or("", |t| t.name.as_str());
            // The hit sits on `#[ignore`; its span reaches the attribute's `]`, past a reason on a later line.
            let mut hit = file.hit(hash, Rule::IgnoreWithoutReason, test, "#[ignore] gives no reason".into());
            hit.last = matching(m, bracket).map_or(hit.line, |close| file.lines.of(close));
            out.push(hit);
        }
    }
    out
}

/// The body of an ordinary or raw string literal used as an ignore reason.
fn ignore_reason(src: &[u8]) -> Option<&[u8]> {
    if src.first() == Some(&b'"') {
        return src.get(1..string_end(src, 1).saturating_sub(1));
    }
    let raw = src.strip_prefix(b"r")?;
    let hashes = raw.iter().take_while(|&&c| c == b'#').count();
    if raw.get(hashes) != Some(&b'"') {
        return None;
    }
    let body = hashes + 2;
    let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
    let end = find(src, &close, body)?;
    src.get(body..end)
}

/// What the file's `use` items bring in for a `thread::spawn` call.
#[derive(Clone, Copy)]
struct Imports {
    /// `spawn` names `std::thread::spawn`.
    spawn: bool,
    /// `thread` names `std::thread`.
    thread: bool,
}

fn sleep_hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    // A bare `sleep(…)` counts only where a `use` brings in `thread::sleep`.
    let imported = thread_import(m, "sleep");
    let imports = Imports { spawn: thread_import(m, "spawn"), thread: std_thread_import(m) };
    words(m, b"sleep", 0, m.len())
        .into_iter()
        .filter(|&at| {
            if !in_regions(&file.regions, at) || m.get(skip_ws(m, at + "sleep".len())) != Some(&b'(') {
                return false;
            }
            let before = m[..at].trim_ascii_end();
            let path = before.strip_suffix(b"::").map(<[u8]>::trim_ascii_end);
            let thread_sleep = match path {
                Some(p) => p.ends_with(b"thread") && !p.ends_with(b"_thread"),
                None => imported && !before.ends_with(b".") && !before.ends_with(b"fn"),
            };
            thread_sleep && !polls_or_releases(m, at, imports)
        })
        .map(|at| {
            let mut hit = file.hit(at, Rule::Sleep, file.test_at(at), "sleeps in test code".into());
            // An edit to the loop or spawn around the sleep can remove what exempted it.
            if let Some((name, _)) = expression_closure_call(m, at).filter(|&(name, end)| &m[name..end] == b"spawn") {
                let end = spawn_statement_end(m, name).unwrap_or(m.len().saturating_sub(1));
                hit.gates.extend(file.lines.of(name)..=file.lines.of(end));
            } else if let Some(WaitBlock { start, open, through_other }) = wait_block(m, at) {
                let head_at = start + (m[start..open].len() - m[start..open].trim_ascii_start().len());
                if !through_other || closure_head(m[start..open].trim_ascii()) {
                    let close = matching(m, open).unwrap_or(m.len().saturating_sub(1));
                    // A spawn's span runs through the statement, which holds the use of its handle.
                    let close = closure_spawn(m, start, open).and_then(|s| spawn_statement_end(m, s)).map_or(close, |end| end.max(close));
                    hit.gates.extend(file.lines.of(head_at)..=file.lines.of(close));
                }
            }
            hit
        })
        .collect()
}

/// Whether a `use` brings in `std::thread::<name>` under its own name, alone or in a `thread::{…}`
/// list. An alias (`thread::spawn as spawn_thread`) brings in another name, and `crate::thread`
/// is not the standard library's module.
fn thread_import(m: &[u8], name: &str) -> bool {
    let path = format!("thread::{name}");
    let alias = format!("as{name}");
    words(m, b"use", 0, m.len()).into_iter().any(|u| {
        // `norm` drops spaces, so `spawn as s` reads `spawnass`.
        let item = norm(&m[u..statement_end(m, u)]);
        let named = |i: usize| {
            let rest = &item[i + path.len()..];
            let rest = rest.strip_prefix(alias.as_str()).unwrap_or(rest);
            !item.as_bytes()[..i].last().copied().is_some_and(is_ident) && !rest.bytes().next().is_some_and(is_ident)
        };
        item.match_indices(&path).any(|(i, _)| named(i) && under_std(&item[..i]))
            || item.match_indices("thread::{").any(|(i, _)| {
                let list = &item[i + "thread::{".len()..];
                let list = &list[..list.find('}').unwrap_or(list.len())];
                under_std(&item[..i]) && !words(list.as_bytes(), name.as_bytes(), 0, list.len()).is_empty()
            })
    })
}

/// Whether a member of a `use` item whose normalized text before the member is `pre` sits directly
/// under `std`: right after `use std::`, or a top-level member of a `use std::{…}` list.
fn under_std(pre: &str) -> bool {
    let pre = pre.strip_prefix("use").unwrap_or(pre);
    let pre = pre.strip_prefix("::").unwrap_or(pre);
    let Some(rest) = pre.strip_prefix("std::") else { return false };
    rest.is_empty() || (rest.starts_with('{') && rest.ends_with(['{', ',']) && rest.matches('{').count() == 1 + rest.matches('}').count())
}

/// Whether a `use` binds the name `thread` to `std::thread`: `use std::thread;`,
/// `use std::{thread, …};` or `use std::thread::{self, …};`.
fn std_thread_import(m: &[u8]) -> bool {
    words(m, b"use", 0, m.len()).into_iter().any(|u| {
        let item = norm(&m[u..statement_end(m, u)]);
        words(item.as_bytes(), b"thread", 0, item.len()).into_iter().any(|i| {
            let after = &item[i + "thread".len()..];
            // `{self as worker}` binds another name.
            let self_member =
                after.strip_prefix("::{").is_some_and(|list| list[..list.find('}').unwrap_or(list.len())].split(',').any(|x| x == "self"));
            under_std(&item[..i]) && (after.is_empty() || after.starts_with([';', ',', '}']) || self_member)
        })
    })
}

/// Calls that pass a value through without reading any state, such as the `unwrap` of
/// `elapsed().checked_sub(D).unwrap()`.
const PASS_THROUGH_CALLS: &[&str] = &["unwrap", "expect", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];

/// Macros that print or log their arguments, such as the `println!("{}", t0.elapsed())` of a
/// wait on the clock.
const LOG_MACROS: &[&str] = &["print!", "println!", "eprint!", "eprintln!", "trace!", "debug!", "info!", "warn!", "error!", "log!"];

/// Calls that only read or build a time, which a wait on the clock alone makes.
const TIME_CALLS: &[&str] = &[
    "sleep",
    "now",
    "elapsed",
    "duration_since",
    "saturating_duration_since",
    "checked_sub",
    "checked_add",
    "from_millis",
    "from_secs",
    "from_micros",
    "from_nanos",
    "from_secs_f32",
    "from_secs_f64",
    "as_secs",
    "as_millis",
    "as_micros",
    "as_nanos",
    "as_secs_f32",
    "as_secs_f64",
    "subsec_millis",
    "subsec_micros",
    "subsec_nanos",
    "mul_f32",
    "mul_f64",
];

/// Types whose `now()` reads the clock.
const CLOCK_TYPES: &[&[u8]] = &[b"Instant", b"SystemTime"];

/// Calls that wait at most a given time and report when the wait runs out; `timeout` only as a
/// function (`tokio::time::timeout`), not as a method.
const TIMEOUT_CALLS: &[&str] = &["recv_timeout", "recv_deadline", "wait_timeout", "wait_timeout_ms", "wait_timeout_while", "timeout"];

/// Assertions in test code that bound the time something takes, or that pass when a wait times out.
fn wall_clock_hits(file: &File) -> Vec<Hit> {
    if file.regions.is_empty() {
        return vec![];
    }
    let mut masked = std::borrow::Cow::Borrowed(file.m.as_slice());
    for (from, to) in stringify_args(&file.m, 0, file.m.len()) {
        blank(masked.to_mut(), from + 1, to);
    }
    let assertions: Vec<_> = macro_calls(&masked, 0, masked.len()).into_iter().filter(|a| is_assert_macro(&a.name)).collect();
    // Failure messages run only after the assertion fails.
    for a in &assertions {
        let checked = guard_arg_count(&a.name);
        if checked > 0
            && let Some(&(from, _)) = a.args.get(checked)
            && let Some(&(_, to)) = a.args.last()
        {
            blank(masked.to_mut(), from, to);
        }
    }
    let m = masked.as_ref();
    let modules = ModuleIndex::new(m);
    let disabled: Vec<_> = file.cfgs.iter().filter(|cfg| cfg_expr_value(&cfg.pred, &|_| None) == Some(false)).map(|cfg| cfg.span).collect();
    let active = |at| !disabled.iter().any(|&(from, to)| from <= at && at <= to);
    let time_modules = time_module_imports(m, &modules, &file.cfgs, &active);
    let tokio_path = |at| tokio_instant_path(m, at, &time_modules, &modules);
    let tokio_clock_uses: Vec<_> =
        words(m, b"Instant", 0, m.len()).into_iter().filter(|&at| active(at) && tokio_path(at)).map(|at| modules.at(at)).collect();
    let functions = words(m, b"fn", 0, m.len());
    let local_timeout_modules: Vec<_> = functions
        .iter()
        .copied()
        .filter(|&at| active(at) && item_at(m, at).is_some_and(|(name, _, _, _)| name == b"timeout"))
        .map(|at| modules.at(at))
        .collect();
    // The bodies of the functions in test code, for the locals an assertion reads.
    let bodies: Vec<(usize, usize)> = functions
        .into_iter()
        .filter(|&at| in_regions(&file.regions, at))
        .filter_map(|at| item_at(m, at).map(|(_, _, open, close)| (open, close)))
        .collect();
    let patterns: Vec<_> = words(m, b"let", 0, m.len()).into_iter().map(|at| (at + 3, let_pattern_end(m, at + 3))).collect();
    assertions
        .iter()
        .filter(|a| m[a.at] != b' ' && in_regions(&file.regions, a.at))
        .filter_map(|a| {
            let checked_args = &a.args[..guard_arg_count(&a.name).max(1).min(a.args.len())];
            let &(last_from, last_to) = checked_args.last()?;
            // Each nested assertion checks its own operands.
            let mut operands = std::borrow::Cow::Borrowed(m);
            let first_nested = assertions.partition_point(|nested| nested.at <= a.at);
            for nested in assertions[first_nested..].iter().take_while(|nested| nested.at < last_to) {
                let open = skip_ws(m, nested.at + nested.name.len() + 1);
                if m[nested.at] != b' '
                    && let Some(close) = matching(m, open).filter(|&close| close < last_to)
                {
                    blank(operands.to_mut(), nested.at, close + 1);
                }
            }
            let operands = operands.as_ref();
            let checked: Vec<_> = checked_args.iter().map(|&(f, t)| block_tail(operands, f, t)).collect();
            let body = bodies.iter().filter(|&&(open, close)| open < a.at && a.at < close).max_by_key(|&&(open, _)| open);
            let bindings = body.map_or_else(Vec::new, |&(open, close)| value_bindings(operands, open, close, last_to));
            let visible =
                |name: &str, decl, at| body.is_some_and(|&(open, close)| shadow_binding(&m[open..=close], name, at - open) == Some(decl - open));
            let module = modules.at(a.at);
            let elapsed =
                !tokio_clock_uses.contains(&module) && !time_modules.iter().any(|i| i.item == "Instant" && i.tokio && i.visible_in(a.at, module));
            let reads = |f, t| clock_read_spans(operands, f, t, elapsed, &tokio_path, &time_modules, &modules);
            let reads_local =
                |code: &[u8], name: &str, decl, from, to| names_local(code, name.as_bytes(), from, to, &patterns, |at| visible(name, decl, at));
            let mut lets: Vec<_> = checked
                .iter()
                .flat_map(|&(f, t)| {
                    let available = bindings.partition_point(|((_, _, _, end), _, _)| *end < f);
                    let locals = bound_locals(operands, &bindings[..available], &reads, &|name, decl, f, t| reads_local(operands, name, decl, f, t));
                    locals
                        .into_iter()
                        .filter(move |(name, decl, _)| reads_local(operands, name, *decl, f, t))
                        .flat_map(|(_, _, spans)| spans)
                        .chain(reads(f, t))
                })
                .collect();
            let has_clock = !lets.is_empty();
            let attr = body.and_then(|&(open, _)| file.tests.iter().find(|t| t.open == open)).and_then(|t| tokio_test_attr(m, t));
            let paused = attr.is_some_and(|(from, to)| starts_paused(&m[from + 2..to]));
            let checked: Vec<_> = checked.iter().map(|&(f, t)| &operands[f..t]).collect();
            let import_spans = RefCell::new(Vec::new());
            let clock = WaitClock {
                paused,
                bare_timeout_is_tokio: !local_timeout_modules.contains(&module),
                code: operands,
                body: body.copied(),
                imports: &time_modules,
                modules: &modules,
                import_spans: &import_spans,
            };
            let waits = timeout_sources(operands, a, &checked, &bindings, &visible, clock);
            let attr = attr.filter(|_| {
                waits.is_some()
                    && !paused
                    && timeout_sources(operands, a, &checked, &bindings, &visible, WaitClock { paused: true, ..clock }).is_none()
            });
            if let Some(waits) = waits {
                lets.extend(waits);
            } else if !has_clock {
                return None;
            }
            let note = if has_clock { "compares a clock reading" } else { "passes when a wait times out" };
            let note = format!("{}! {note}", a.name);
            let mut hit = file.hit(a.at, Rule::WallClock, file.test_at(a.at), note);
            let end = last_from + m[last_from..last_to].trim_ascii_end().len();
            hit.last = hit.last.max(file.lines.of(end.saturating_sub(1)));
            // An edit to a `let` the assertion reads, through a chain of locals, can make it read the clock.
            for (from, to) in lets {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
                if let Some(&(open, _)) = body {
                    hit.gates.extend(clock_execution_gates(operands, open, a.at, from).into_iter().map(|at| file.lines.of(at)));
                }
            }
            if let Some((from, to)) = attr {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            hit.gates.sort_unstable();
            hit.gates.dedup();
            Some(hit)
        })
        .collect()
}

/// The test's `#[tokio::test…]` attribute, from its `#` to its `]`.
fn tokio_test_attr(m: &[u8], test: &TestFn) -> Option<(usize, usize)> {
    let mut at = test.attr;
    while at < test.fn_at && m[at..].starts_with(b"#[") {
        let end = matching(m, at + 1).filter(|&end| end < test.fn_at)?;
        let attr = &m[at + 2..end];
        let path = attr.split(|&c| c == b'(').next().unwrap_or_default();
        if matches!(norm(path).as_str(), "tokio::test" | "::tokio::test") {
            return Some((at, end));
        }
        at = skip_ws(m, end + 1);
    }
    None
}

/// Whether `#[tokio::test(…, start_paused = true, …)]` runs the test on Tokio's paused clock.
fn starts_paused(attr: &[u8]) -> bool {
    attr.iter().position(|&c| c == b'(').is_some_and(|open| {
        matching(attr, open).is_some_and(|close| split_args(attr, open + 1, close).into_iter().any(|(f, t)| norm(&attr[f..t]) == "start_paused=true"))
    })
}

/// The compared clock readings and their contributing imports in `m[from..to]`.
fn clock_read_spans(
    m: &[u8],
    from: usize,
    to: usize,
    elapsed: bool,
    tokio_path: &dyn Fn(usize) -> bool,
    imports: &[TimeImport],
    modules: &ModuleIndex,
) -> Vec<(usize, usize)> {
    let mut spans = vec![];
    for (at, name, method) in calls_at(m, from, to) {
        if method {
            if elapsed && name == "elapsed" && compared(m, from, at) {
                spans.push((at, at));
            }
            continue;
        }
        let path = m[..at].trim_ascii_end();
        let Some(head) = path.strip_suffix(b"::").map(<[u8]>::trim_ascii_end).filter(|_| name == "now") else { continue };
        let n = head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let (prefix, ty) = head.split_at(head.len() - n);
        let qualified = prefix.trim_ascii_end().ends_with(b"::");
        let import = if qualified {
            time_module_qualifier(prefix).and_then(|name| time_import_at(at, imports, modules, "", name))
        } else {
            time_import_at(at, imports, modules, "Instant", ty).or_else(|| time_import_at(at, imports, modules, "SystemTime", ty))
        };
        if (CLOCK_TYPES.contains(&ty) || !qualified && import.is_some())
            && !import.is_some_and(|i| i.tokio)
            && (ty != b"Instant" || !tokio_path(prefix.len()))
            && compared(m, from, at)
        {
            spans.push((at, at));
            if let Some(import) = import {
                spans.extend_from_slice(&import.sources);
            }
        }
    }
    spans
}

/// The names a normalized use tree imports for `path`.
fn imported_names<'a>(tree: &'a str, path: &[&'a str]) -> Vec<&'a str> {
    if let Some(group) = tree.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) {
        return split_args(group.as_bytes(), 0, group.len()).into_iter().flat_map(|(f, t)| imported_names(&group[f..t], path)).collect();
    }
    match path {
        [name] => {
            if tree == *name || tree == "*" {
                vec![tree]
            } else if let Some(group) = tree.strip_prefix(*name).and_then(|tail| tail.strip_prefix("::")).filter(|tail| tail.starts_with('{')) {
                imported_names(group, &["self"])
                    .into_iter()
                    .filter(|&imported| imported != "*")
                    .map(|imported| if imported == "self" { *name } else { imported })
                    .collect()
            } else {
                tree.strip_prefix(*name).and_then(|tail| tail.strip_prefix(" as ")).into_iter().collect()
            }
        }
        [name, rest @ ..] => {
            tree.strip_prefix(*name).and_then(|tail| tail.strip_prefix("::")).map_or_else(Vec::new, |tail| imported_names(tail, rest))
        }
        [] => vec![],
    }
}

/// A visible clock import or local module that shadows one.
#[derive(Clone)]
struct TimeImport {
    name: String,
    item: &'static str,
    open: usize,
    close: usize,
    tokio: bool,
    glob: bool,
    sources: Vec<(usize, usize)>,
    module: Option<usize>,
}

impl TimeImport {
    fn visible_in(&self, at: usize, module: Option<usize>) -> bool {
        self.open <= at && at < self.close && self.module == module
    }
}

/// The `use` declarations that import a clock module or its clock-related symbols.
fn time_module_imports(m: &[u8], modules: &ModuleIndex, cfgs: &[CfgSpan], active: &dyn Fn(usize) -> bool) -> Vec<TimeImport> {
    let mut imports = vec![];
    let uses: Vec<_> = words(m, b"use", 0, m.len()).into_iter().filter(|&at| active(at)).collect();
    for &at in &uses {
        let end = statement_end(m, at);
        let tree = norm_words(&m[at + 3..end]);
        let tree = tree.strip_prefix("::").unwrap_or(&tree);
        for krate in ["tokio", "std"] {
            for item in ["", "Instant", "SystemTime", "timeout"] {
                let names = if item.is_empty() { imported_names(tree, &[krate, "time"]) } else { imported_names(tree, &[krate, "time", item]) };
                for name in names.into_iter().filter(|name| !item.is_empty() || *name != "*") {
                    let (open, close) = enclosing_block(m, at).and_then(|(open, _)| Some((open, matching(m, open)?))).unwrap_or((0, m.len()));
                    let module = modules.at(at);
                    imports.push(TimeImport {
                        name: name.to_owned(),
                        item,
                        open,
                        close,
                        tokio: krate == "tokio",
                        glob: name == "*",
                        sources: time_import_sources(cfgs, at, end),
                        module,
                    });
                }
            }
        }
    }
    // A module declared inside a block can shadow an imported time module from outside it.
    let mut local_modules = words(m, b"mod", 0, m.len())
        .into_iter()
        .filter(|&at| active(at))
        .filter_map(|at| {
            let name = skip_ws(m, at + 3);
            let end = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
            if end == name || !matches!(m.get(skip_ws(m, end)), Some(b'{' | b';')) {
                return None;
            }
            let (open, close) = enclosing_block(m, at).and_then(|(open, _)| Some((open, matching(m, open)?))).unwrap_or((0, m.len()));
            Some(TimeImport {
                name: String::from_utf8_lossy(&m[name..end]).into_owned(),
                item: "",
                open,
                close,
                tokio: false,
                glob: false,
                sources: vec![],
                module: modules.at(at),
            })
        })
        .collect();
    imports.append(&mut local_modules);
    inherit_time_imports(m, modules, cfgs, &uses, &mut imports);
    imports
}

/// An import's availability can change through either its declaration or a covering cfg.
fn time_import_sources(cfgs: &[CfgSpan], at: usize, end: usize) -> Vec<(usize, usize)> {
    std::iter::once((at, end)).chain(cfgs.iter().filter(|cfg| cfg.span.0 <= at && at <= cfg.span.1).map(|cfg| (cfg.at, cfg.end))).collect()
}

fn inherit_time_imports(m: &[u8], modules: &ModuleIndex, cfgs: &[CfgSpan], uses: &[usize], imports: &mut Vec<TimeImport>) {
    let mut descendants: Vec<_> = uses
        .iter()
        .filter_map(|&at| {
            let end = statement_end(m, at);
            words(m, b"super", at + 3, end).first()?;
            let open = modules.at(at)?;
            let (parent, depth) = modules.parents[&open];
            Some((depth, open, parent, at, end))
        })
        .collect();
    descendants.sort_unstable();
    for (_, module, parent, at, end) in descendants {
        let tree = norm_words(&m[at + 3..end]);
        let sources = time_import_sources(cfgs, at, end);
        let (open, close) = enclosing_block(m, at).and_then(|(open, _)| Some((open, matching(m, open)?))).unwrap_or((0, m.len()));
        let mut parent_symbols = BTreeMap::new();
        for import in imports.iter().filter(|i| i.module == parent && i.open == parent.unwrap_or(0)) {
            let symbol = if import.name == "*" { import.item } else { &import.name };
            let previous = parent_symbols.entry((import.item, symbol)).or_insert(import);
            if !import.glob {
                *previous = import;
            }
        }
        let inherited: Vec<_> = parent_symbols
            .into_iter()
            .flat_map(|((_, symbol), import)| {
                let sources = &sources;
                imported_names(&tree, &["super", symbol]).into_iter().map(move |name| {
                    let mut import = import.clone();
                    import.name = if name == "*" { symbol.to_owned() } else { name.to_owned() };
                    import.glob = name == "*";
                    import.open = open;
                    import.close = close;
                    import.module = Some(module);
                    import.sources.extend_from_slice(sources);
                    import
                })
            })
            .collect();
        imports.extend(inherited);
    }
}

fn time_import_at<'a>(at: usize, imports: &'a [TimeImport], modules: &ModuleIndex, item: &str, name: &[u8]) -> Option<&'a TimeImport> {
    let module = modules.at(at);
    imports
        .iter()
        .filter(|i| i.item == item && (i.name.as_bytes() == name || name == item.as_bytes() && i.name == "*") && i.visible_in(at, module))
        .max_by_key(|i| (i.open, !i.glob))
}

fn time_module_qualifier(prefix: &[u8]) -> Option<&[u8]> {
    let path = prefix.trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
    let n = path.iter().rev().take_while(|&&c| is_ident(c)).count();
    let (head, name) = path.split_at(path.len() - n);
    (n > 0 && !head.trim_ascii_end().ends_with(b"::")).then_some(name)
}

/// Whether `Instant` at `at` is qualified by `tokio::time` or its imported name.
fn tokio_instant_path(m: &[u8], at: usize, imports: &[TimeImport], modules: &ModuleIndex) -> bool {
    let Some(path) = m[..at].trim_ascii_end().strip_suffix(b"::").map(<[u8]>::trim_ascii_end) else { return false };
    let n = path.iter().rev().take_while(|&&c| is_ident(c)).count();
    let (head, name) = path.split_at(path.len() - n);
    if let Some(owner) = head.trim_ascii_end().strip_suffix(b"::") {
        return name == b"time" && owner.trim_ascii_end().strip_suffix(b"tokio").is_some_and(|prefix| !prefix.last().copied().is_some_and(is_ident));
    }
    time_import_at(at, imports, modules, "", name).is_some_and(|i| i.tokio)
}

/// Whether the value at `at` is compared by the assertion operand that starts at `from`, rather
/// than passed to a call: every bracket around it inside the operand is a group, an index, a macro,
/// a tuple constructor (`Some(…)`) or a call of a [`TIME_CALLS`] or [`PASS_THROUGH_CALLS`] name.
fn compared(m: &[u8], from: usize, at: usize) -> bool {
    let mut at = at;
    while let Some(open) = enclosing_open(m, at).filter(|&o| o >= from) {
        if m[open] == b'(' {
            let before = turbofish_head(m[..open].trim_ascii_end());
            let n = before.iter().rev().take_while(|&&c| is_ident(c)).count();
            let name = &before[before.len() - n..];
            let passes = name.is_empty() || name[0].is_ascii_uppercase() || TIME_CALLS.iter().chain(PASS_THROUGH_CALLS).any(|c| c.as_bytes() == name);
            if !passes {
                return false;
            }
        }
        at = open;
    }
    true
}

/// `before` without the turbofish arguments it ends with (`get::<Entry>` gives `get`), else
/// `before` itself.
fn turbofish_head(before: &[u8]) -> &[u8] {
    if !before.ends_with(b">") {
        return before;
    }
    let mut depth = 0usize;
    for i in (0..before.len()).rev() {
        match before[i] {
            b'>' => depth += 1,
            b'<' if depth == 1 => return before[..i].trim_ascii_end().strip_suffix(b"::").map_or(before, <[u8]>::trim_ascii_end),
            b'<' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    before
}

/// Whether `m[from..to]` reads the visible local `name` where its value is compared ([`compared`]).
fn names_local(m: &[u8], name: &[u8], from: usize, to: usize, patterns: &[(usize, usize)], visible: impl Fn(usize) -> bool) -> bool {
    words(m, name, from, to).into_iter().any(|p| {
        let before = m[..p].trim_ascii_end();
        let after = skip_ws(m, p + name.len());
        let bang = m.get(after) == Some(&b'!') && m.get(after + 1) != Some(&b'=');
        let path_or_field_label = match &m[after..] {
            [b':', b':', ..] => true,
            [b':', ..] => enclosing_open(m, p)
                .is_some_and(|open| m[open] == b'{' && m[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || c == b'>')),
            _ => false,
        };
        !before.ends_with(b".")
            && !before.ends_with(b"::")
            && !bang
            && m.get(after) != Some(&b'(')
            && !path_or_field_label
            && !patterns.iter().take_while(|&&(start, _)| start <= p).any(|&(_, end)| p < end)
            && compared(m, from, p)
            && visible(p)
    })
}

/// A local's name, declaration offset and value source spans.
type Bound = (String, usize, Vec<(usize, usize)>);

/// The names in a pattern and their positions within a tuple pattern.
type BindingNames = Vec<(String, Option<TupleBinding>)>;

#[derive(Clone, Copy)]
struct TupleBinding {
    index: usize,
    arity: usize,
    rest: Option<usize>,
}

impl TupleBinding {
    fn element(self, len: usize) -> Option<usize> {
        match self.rest {
            Some(rest) if len >= self.arity - 1 => Some(if self.index < rest { self.index } else { len - (self.arity - self.index) }),
            None if len == self.arity => Some(self.index),
            _ => None,
        }
    }
}

/// A statement's start, the names it binds, the offset of its value and its end.
type ValueStatement = (usize, BindingNames, usize, usize);

/// A value binding records a statement, its declaration offset, and whether the assignment may
/// not have run before the assertion.
type ValueBinding = (ValueStatement, usize, bool);

/// The function returns locals whose values `reads` accepts directly or that trace to a visible local with such a value.
/// An assignment that may not have run adds its sources to the local's earlier ones instead of
/// replacing them.
fn bound_locals(
    m: &[u8],
    bindings: &[ValueBinding],
    reads: &dyn Fn(usize, usize) -> Vec<(usize, usize)>,
    reads_local: &dyn Fn(&str, usize, usize, usize) -> bool,
) -> Vec<Bound> {
    let mut out: Vec<Bound> = vec![];
    for ((at, names, value, end), decl, conditional) in bindings {
        let tuple = if names.iter().any(|(_, pos)| pos.is_some()) { tuple_elements(m, *value, *end) } else { vec![] };
        let next: Vec<_> = names
            .iter()
            .filter_map(|(name, pos)| {
                let (from, to) = pos.and_then(|pos| pos.element(tuple.len())).and_then(|i| tuple.get(i).copied()).unwrap_or((*value, *end));
                let (from, to) = block_tail(m, from, to);
                let mut spans: Vec<_> = out
                    .iter()
                    .filter(|(local, source, _)| reads_local(local, *source, from, to))
                    .flat_map(|(_, _, spans)| spans.iter().copied())
                    .collect();
                spans.extend(reads(from, to));
                if spans.is_empty() {
                    return None;
                }
                spans.push((*at, *end));
                spans.sort_unstable();
                spans.dedup();
                Some((name.clone(), *decl, spans))
            })
            .collect();
        if !conditional {
            out.retain(|(local, source, _)| source != decl || !names.iter().any(|(name, _)| name == local));
        }
        for (name, decl, spans) in next {
            if *conditional && let Some((_, _, existing)) = out.iter_mut().find(|(local, source, _)| local == &name && source == &decl) {
                existing.extend(spans);
                existing.sort_unstable();
                existing.dedup();
            } else {
                out.push((name, decl, spans));
            }
        }
    }
    out
}

/// The value of a plain block comes from its tail expression, after any statements.
fn block_tail(m: &[u8], mut from: usize, mut to: usize) -> (usize, usize) {
    loop {
        from = skip_ws(m, from).min(to);
        to = from + m[from..to].trim_ascii_end().len();
        if from == to || matching(m, from) != Some(to - 1) {
            return (from, to);
        }
        match m[from] {
            b'{' => {
                from += 1;
                to -= 1;
                from = block_tail_start(m, from, to);
            }
            b'(' if split_args(m, from + 1, to - 1).len() == 1 && !m[from + 1..to - 1].trim_ascii_end().ends_with(b",") => {
                from += 1;
                to -= 1;
            }
            _ => return (from, to),
        }
    }
}

fn block_tail_start(m: &[u8], from: usize, to: usize) -> usize {
    let mut start = skip_ws(m, from).min(to);
    let mut at = start;
    while at < to {
        match m[at] {
            b';' => {
                at += 1;
                start = skip_ws(m, at).min(to);
            }
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(m, at).filter(|&close| close < to) else { break };
                let next = skip_ws(m, close + 1).min(to);
                let head = &m[start..at];
                let block_statement = head.is_empty()
                    || [b"if".as_slice(), b"match", b"loop", b"while", b"for", b"unsafe"]
                        .iter()
                        .any(|keyword| head.strip_prefix(*keyword).is_some_and(|tail| !tail.first().copied().is_some_and(is_ident)));
                if m[at] == b'{'
                    && block_statement
                    && next < to
                    && (is_ident(m[next]) || m[next] == b'!' && m.get(next + 1) != Some(&b'='))
                    && !m[next..to].strip_prefix(b"else").is_some_and(|tail| !tail.first().copied().is_some_and(is_ident))
                {
                    start = next;
                }
                at = close + 1;
            }
            _ => at += 1,
        }
    }
    start
}

/// The element spans of the tuple literal in `m[from..to]`, through grouping parentheses, else none.
fn tuple_elements(m: &[u8], mut from: usize, mut to: usize) -> Vec<(usize, usize)> {
    loop {
        from = skip_ws(m, from).min(to);
        to = from + m[from..to].trim_ascii_end().len();
        if from >= to || m[from] != b'(' || matching(m, from) != Some(to - 1) {
            return vec![];
        }
        from += 1;
        to -= 1;
        let parts = split_args(m, from, to);
        if parts.len() != 1 || m[from..to].trim_ascii_end().ends_with(b",") {
            return parts;
        }
    }
}

/// The function returns declarations and assignments before `to` in order of completion. A declaration without an
/// initializer has an empty value span. An assignment ends at its `;` or at the end of its block,
/// and an assignment that is a match arm's body without braces ends at the arm's `,`. An assignment
/// to a move closure's copy of a local, or in a closure that is never called, is left out when the
/// assertion is outside that closure.
fn value_bindings(m: &[u8], open: usize, close: usize, to: usize) -> Vec<ValueBinding> {
    let body = &m[open..=close];
    let declarations = value_declarations(m, open, to);
    let mut out = vec![];
    for eq in (open..to).filter(|&i| m[i] == b'=' && m.get(i + 1) != Some(&b'=') && !b"=!<>+-*/%&|^".contains(&m[i - 1])) {
        let lhs = m[..eq].trim_ascii_end();
        let n = lhs.iter().rev().take_while(|&&c| is_ident(c)).count();
        let at = lhs.len() - n;
        let arm = m[..at].trim_ascii_end().ends_with(b"=>");
        if n == 0 || lhs[at].is_ascii_digit() || !(arm || at_statement_start(m, at)) {
            continue;
        }
        let end = if arm { arm_end(m, eq) } else { statement_end(m, eq) }.min(block_close(m, at));
        if end >= to {
            continue;
        }
        let name = String::from_utf8_lossy(&lhs[at..]);
        let target = declarations.iter().rev().find(|((_, names, _, end), close)| *end < at && at < *close && names.iter().any(|(n, _)| n == &*name));
        if let Some(((decl, ..), scope_end)) = target
            && shadow_binding(body, &name, at - open).is_none_or(|inner| inner + open <= *decl)
        {
            if !runs_with_assertion_within(m, open, to, at, &[], true) {
                continue;
            }
            let conditional = !assignment_reaches(m, at, to.min(*scope_end));
            // A move closure writes its own copy, and a closure that is never called writes nothing.
            if conditional
                && (move_closure_copy_end(m, *decl, close, at, &name).is_some_and(|until| until < to)
                    || async_move_copy_end(m, *decl, at, &name).is_some_and(|until| until < to)
                    || in_unused_async_block(m, open, to, at)
                    || in_uncalled_closure(m, open, close, at, &[], true) && !in_uncalled_closure(m, open, close, to, &[], true))
            {
                continue;
            }
            out.push(((at, vec![(name.into_owned(), None)], eq + 1, end), *decl, conditional));
        }
    }
    out.extend(declarations.into_iter().map(|(binding, _)| {
        let decl = binding.0;
        (binding, decl, false)
    }));
    out.sort_by_key(|&((_, _, _, end), _, _)| end);
    out
}

/// The function returns the index of the `,` or `;` that ends the match arm body starting at `from`,
/// outside brackets, or the end of `m`.
fn arm_end(m: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < m.len() {
        let past = skip_turbofish(m, at).max(qualified_path_end(m, from, at));
        if past > at {
            at = past;
            continue;
        }
        match m[at] {
            b',' | b';' => return at,
            b'(' | b'[' | b'{' => match matching(m, at) {
                Some(close) => at = close + 1,
                None => return m.len(),
            },
            _ => at += 1,
        }
    }
    m.len()
}

fn in_sibling_arm(m: &[u8], from: usize, at: usize, to: usize) -> bool {
    (from..at.saturating_sub(1)).filter(|&arrow| &m[arrow..arrow + 2] == b"=>").any(|arrow| {
        let first = skip_ws(m, arrow + 2);
        let Some(owner) = enclosing_open(m, arrow).filter(|&open| m[open] == b'{') else { return false };
        let close = matching(m, owner).unwrap_or(m.len());
        let last = if m.get(first) == Some(&b'{') { matching(m, first).map_or(close, |end| end + 1) } else { arm_end(m, first).min(close) };
        first <= at && at < last && owner < to && to < close && !(first <= to && to < last)
    })
}

fn in_unused_async_block(b: &[u8], from: usize, to: usize, start: usize) -> bool {
    async_execution_sites(b, from, to, start, &[]).is_none()
}

fn async_execution_sites(b: &[u8], from: usize, to: usize, start: usize, active: &[usize]) -> Option<Vec<usize>> {
    let mut sites = vec![];
    for open in (from..start).filter(|&open| b[open] == b'{') {
        let Some(close) = matching(b, open).filter(|&close| start < close && close < to) else { continue };
        let Some((kw, _)) = async_block_keyword(b, from, open) else { continue };
        let uses: Vec<_> = future_uses(b, from, to, kw, close + 1, 0)
            .into_iter()
            .filter(|site| runs_with_assertion_within(b, from, to, site.at, active, true))
            .collect();
        if uses.is_empty() {
            return None;
        }
        sites.extend(uses.into_iter().flat_map(|site| site.gates));
    }
    Some(sites)
}

fn clock_execution_gates(b: &[u8], from: usize, to: usize, start: usize) -> Vec<usize> {
    let mut pending = vec![start];
    let mut visited = HashSet::new();
    let mut gates = vec![];
    while let Some(at) = pending.pop() {
        if !visited.insert(at) || at != start && !runs_with_assertion_within(b, from, to, at, &[], true) {
            continue;
        }
        gates.extend(consumer_gates(b, at));
        let closures = closure_execution_sites(b, from, to, at, &[], true);
        let futures = async_execution_sites(b, from, to, at, &[]);
        for site in closures.into_iter().flatten().chain(futures.into_iter().flatten()) {
            gates.push(site);
            if !visited.contains(&site) {
                pending.push(site);
            }
        }
    }
    gates.sort_unstable();
    gates.dedup();
    gates
}

/// Whether a statement starts at this offset.
fn at_statement_start(m: &[u8], at: usize) -> bool {
    m[..at].trim_ascii_end().last().is_some_and(|c| matches!(c, b'{' | b';' | b'}'))
}

/// Declarations and the ends of the blocks that contain them.
fn value_declarations(m: &[u8], open: usize, to: usize) -> Vec<(ValueStatement, usize)> {
    let mut declarations = vec![];
    for at in words(m, b"let", open, to) {
        let end = statement_end(m, at);
        if !at_statement_start(m, at) || end >= to {
            continue;
        }
        let eq = let_pattern_end(m, at + 3).min(end);
        let pattern = m[at + 3..annotation_start(m, at + 3, eq)].trim_ascii();
        let tuple = pattern.strip_prefix(b"(").and_then(|p| p.strip_suffix(b")"));
        let parts: Vec<&[u8]> = match tuple {
            Some(inner) => split_args(inner, 0, inner.len()).into_iter().map(|(from, to)| &inner[from..to]).collect(),
            None => vec![pattern],
        };
        let arity = parts.len();
        let rest = parts.iter().position(|p| p.trim_ascii() == b"..");
        let names: BindingNames = parts
            .into_iter()
            .map(|p| {
                let p = p.trim_ascii();
                p.strip_prefix(b"mut").filter(|r| r.first().is_some_and(u8::is_ascii_whitespace)).map_or(p, <[u8]>::trim_ascii)
            })
            .enumerate()
            .filter(|(_, p)| !p.is_empty() && *p != b"_" && p.iter().all(|&c| is_ident(c)))
            .map(|(index, p)| (String::from_utf8_lossy(p).into_owned(), tuple.map(|_| TupleBinding { index, arity, rest })))
            .collect();
        if !names.is_empty() {
            declarations.push(((at, names, (eq + 1).min(end), end), block_close(m, at)));
        }
    }
    declarations
}

/// The innermost loop, arm or closure parameter that shadows `name` at `at`.
fn inner_binding(body: &[u8], name: &str, at: usize) -> Option<usize> {
    for_binding(body, name, at).max(arm_binding(body, name, at)).max(closure_binding(body, name, at))
}

/// The most recent declaration or parameter that binds `name` at `at`.
fn shadow_binding(body: &[u8], name: &str, at: usize) -> Option<usize> {
    let_binding(body, name.as_bytes(), at).max(inner_binding(body, name, at))
}

/// Whether the assignment reaches `to` in the same block or through plain blocks.
fn assignment_reaches(m: &[u8], mut at: usize, to: usize) -> bool {
    while let Some(open) = enclosing_open(m, at) {
        if matching(m, open).is_some_and(|close| to <= close) {
            return true;
        }
        if m[open] != b'{' || !m[..open].trim_ascii_end().last().is_some_and(|c| matches!(c, b'{' | b';')) {
            return false;
        }
        at = open;
    }
    false
}

/// A wait's result, a value extracted from it, or a predicate's value on timeout.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitValue {
    Future,
    Result,
    Error,
    CondvarResult,
    CondvarPair,
    CondvarStatus,
    Predicate(bool),
}

/// A tracked local's name, declaration offset, latest value and source spans.
type WaitLocal = (String, usize, Option<WaitValue>, Vec<(usize, usize)>);

#[derive(Clone, Copy)]
struct WaitClock<'a> {
    paused: bool,
    /// The lint treats a bare `timeout` call as Tokio's unless the file defines `fn timeout`
    /// without importing `timeout` from `tokio::time`.
    bare_timeout_is_tokio: bool,
    code: &'a [u8],
    body: Option<(usize, usize)>,
    imports: &'a [TimeImport],
    modules: &'a ModuleIndex,
    import_spans: &'a RefCell<Vec<(usize, usize)>>,
}

/// The statements supplying a timeout check that the assertion expects to pass.
fn timeout_sources(
    m: &[u8],
    assertion: &MacroCall,
    checked: &[&[u8]],
    bindings: &[ValueBinding],
    visible: &dyn Fn(&str, usize, usize) -> bool,
    clock: WaitClock<'_>,
) -> Option<Vec<(usize, usize)>> {
    let mut locals = Vec::new();
    for ((at, names, from, to), decl, _) in bindings.iter().filter(|(_, _, conditional)| !conditional) {
        let mut spans = vec![];
        let (from, value_end) = block_tail(m, *from, *to);
        let value = wait_value(&m[from..value_end], &mut |name| lookup_wait(m, &locals, name, &mut spans, visible), 0, clock);
        spans.append(&mut clock.import_spans.borrow_mut());
        spans.push((*at, *to));
        for (name, pos) in names {
            let part = match (value, pos) {
                (Some(WaitValue::CondvarPair), Some(pos)) if pos.element(2) == Some(1) => Some(WaitValue::CondvarStatus),
                (value, None) => value,
                _ => None,
            };
            locals.push((name.clone(), *decl, part, spans.clone()));
        }
    }
    let name = &assertion.name;
    let predicates = match checked {
        [expr] if guard_arg_count(name) == 1 => timeout_conjuncts(expr)?,
        [_, _] => vec![],
        _ => return None,
    };
    let mut sources = None;
    for predicate in predicates.into_iter().map(Some).chain((checked.len() == 2).then_some(None)) {
        let mut spans = vec![];
        let local = &mut |name: &[u8]| lookup_wait(m, &locals, name, &mut spans, visible);
        let passes = match (predicate, checked) {
            (Some(expr), _) => matches!(wait_value(expr, local, 0, clock), Some(WaitValue::Predicate(true))),
            (None, [left, right]) => wait_comparison(left, right, name.ends_with("_eq"), local, 0, clock) == Some(true),
            _ => false,
        };
        spans.append(&mut clock.import_spans.borrow_mut());
        if passes {
            sources.get_or_insert_with(Vec::new).extend(spans);
        }
    }
    sources
}

/// The tracked value of a bare local, recording the statements that supply it.
fn lookup_wait(
    m: &[u8],
    locals: &[WaitLocal],
    name: &[u8],
    spans: &mut Vec<(usize, usize)>,
    visible: &dyn Fn(&str, usize, usize) -> bool,
) -> Option<WaitValue> {
    let at = wait_source_offset(m, name);
    let (_, _, value, sources) = locals.iter().rev().find(|(local, decl, _, sources)| {
        local.as_bytes() == name && sources.last().is_some_and(|&(_, end)| end < at) && visible(local, *decl, at)
    })?;
    let value = (*value)?;
    spans.extend_from_slice(sources);
    Some(value)
}

/// Each wait parser passes slices of its input, so their start addresses locate the original use.
fn wait_source_offset(code: &[u8], part: &[u8]) -> usize {
    part.as_ptr().addr() - code.as_ptr().addr()
}

/// The conjuncts outside any `||`, unless a literal false conjunct makes the assertion impossible.
fn timeout_conjuncts(expr: &[u8]) -> Option<Vec<&[u8]>> {
    let mut pending = vec![expr];
    let mut parts = vec![];
    while let Some(part) = pending.pop() {
        let part = ungrouped(part);
        let text = std::str::from_utf8(part).ok()?;
        if top_level_contains(text, "||") {
            continue;
        }
        let ands = top_level_at(text, "&&");
        if !ands.is_empty() {
            let mut from = 0;
            for to in ands.into_iter().chain([part.len()]) {
                pending.push(&part[from..to]);
                from = to + 2;
            }
            continue;
        }
        if part == b"false" {
            return None;
        }
        // A conjunct that holds only after a timeout makes the whole assertion depend on one, even
        // when another conjunct needs a different wait to succeed.
        parts.push(part);
    }
    Some(parts)
}

/// The value of a timeout check using equality or inequality.
fn wait_comparison(
    left: &[u8],
    right: &[u8],
    equal: bool,
    local: &mut dyn FnMut(&[u8]) -> Option<WaitValue>,
    depth: usize,
    clock: WaitClock<'_>,
) -> Option<bool> {
    for (value, expected) in [(left, right), (right, left)] {
        let expected = ungrouped(expected);
        if matches!(expected, b"true" | b"false")
            && let Some(WaitValue::Predicate(on_timeout)) = wait_value(value, local, depth + 1, clock)
        {
            return Some((on_timeout == (expected == b"true")) == equal);
        }
        if let Some(kind) = timeout_variant(expected)
            && wait_value(value, local, depth + 1, clock) == Some(kind)
        {
            return Some(equal);
        }
    }
    None
}

/// The wait value tested by a `Timeout` variant.
fn timeout_variant(expr: &[u8]) -> Option<WaitValue> {
    let expr = norm(expr);
    let (path, kind) = if let Some(path) = expr.strip_prefix("Err(").and_then(|tail| tail.strip_suffix(')')) {
        (path, WaitValue::Result)
    } else if expr.ends_with("::Timeout") {
        (expr.as_str(), WaitValue::Error)
    } else {
        return None;
    };
    let path = path.strip_prefix("::").unwrap_or(path);
    (path.split("::").all(|name| !name.is_empty() && name.bytes().all(is_ident)) && path.rsplit("::").next() == Some("Timeout")).then_some(kind)
}

/// A wait-derived expression with a receiver or local that can be traced to its wait.
fn wait_value(expr: &[u8], local: &mut dyn FnMut(&[u8]) -> Option<WaitValue>, depth: usize, clock: WaitClock<'_>) -> Option<WaitValue> {
    if depth > 64 {
        return None;
    }
    let expr = ungrouped(expr);
    let text = std::str::from_utf8(expr).ok()?;
    if top_level_contains(text, "&&") || top_level_contains(text, "||") {
        return None;
    }
    for (op, equal) in [("==", true), ("!=", false)] {
        if let Some(at) = top_level_at(text, op).first().copied() {
            return wait_comparison(&expr[..at], &expr[at + 2..], equal, local, depth, clock).map(WaitValue::Predicate);
        }
    }
    if let Some(inner) = expr.strip_prefix(b"!") {
        return match wait_value(inner, local, depth + 1, clock)? {
            WaitValue::Predicate(value) => Some(WaitValue::Predicate(!value)),
            _ => None,
        };
    }
    if let Some(pattern) = expr.strip_prefix(b"matches!") {
        return wait_matches(pattern.trim_ascii_start(), local, depth, clock);
    }
    wait_receiver(expr, local, depth, clock)
}

/// A pattern check on a wait result or its extracted error.
fn wait_matches(args: &[u8], local: &mut dyn FnMut(&[u8]) -> Option<WaitValue>, depth: usize, clock: WaitClock<'_>) -> Option<WaitValue> {
    let end = args.len().checked_sub(1)?;
    if args.first() != Some(&b'(') || matching(args, 0) != Some(end) {
        return None;
    }
    let parts = split_args(args, 1, end);
    let [(f, t), (g, u)] = parts.as_slice() else { return None };
    let pattern = ungrouped(&args[*g..*u]);
    let (kind, on_timeout) = if let Some(kind) = timeout_variant(pattern) {
        (kind, true)
    } else {
        let pattern = norm_words(pattern);
        let (variant, payload) = pattern.split_once('(')?;
        let payload = payload.strip_suffix(')')?;
        let payload = payload.strip_suffix(',').unwrap_or(payload);
        if !matches!(variant, "Ok" | "Err") || !matches!(payload, "_" | "..") {
            return None;
        }
        (WaitValue::Result, variant == "Err")
    };
    (wait_value(&args[*f..*t], local, depth + 1, clock) == Some(kind)).then_some(WaitValue::Predicate(on_timeout))
}

/// A wait call, local, or a supported operation on its receiver chain.
fn wait_receiver(expr: &[u8], local: &mut dyn FnMut(&[u8]) -> Option<WaitValue>, depth: usize, clock: WaitClock<'_>) -> Option<WaitValue> {
    let mut receiver = |expr: &[u8]| wait_value(expr, local, depth + 1, clock);
    for (suffix, op) in [(&b"await"[..], &b"."[..]), (b"1", b"."), (b"?", b"")] {
        if let Some(base) = expr.strip_suffix(suffix).and_then(|head| head.trim_ascii_end().strip_suffix(op)) {
            return match (suffix, receiver(base)?) {
                (b"await", WaitValue::Future) => Some(WaitValue::Result),
                (b"1", WaitValue::CondvarPair) => Some(WaitValue::CondvarStatus),
                (b"?", WaitValue::CondvarResult) => Some(WaitValue::CondvarPair),
                _ => None,
            };
        }
    }
    if !expr.ends_with(b")") {
        return local(expr);
    }
    let close = expr.len() - 1;
    let open = enclosing_open(expr, close).filter(|&p| expr[p] == b'(')?;
    let head = turbofish_head(expr[..open].trim_ascii_end());
    let n = head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let (lead, name) = head.split_at(head.len() - n);
    let base = lead.trim_ascii_end().strip_suffix(b".");
    if let Some(wait) = wait_call(lead, name, base.is_some(), clock) {
        return Some(wait);
    }
    match (name, receiver(base?)?) {
        (b"is_err", WaitValue::Result) => Some(WaitValue::Predicate(true)),
        (b"is_ok", WaitValue::Result) => Some(WaitValue::Predicate(false)),
        (b"unwrap_err" | b"expect_err", WaitValue::Result) => Some(WaitValue::Error),
        (b"unwrap" | b"expect", WaitValue::CondvarResult) => Some(WaitValue::CondvarPair),
        (b"timed_out", WaitValue::CondvarStatus) => Some(WaitValue::Predicate(true)),
        _ => None,
    }
}

/// The kind of wait a call performs.
fn wait_call(lead: &[u8], name: &[u8], method: bool, clock: WaitClock<'_>) -> Option<WaitValue> {
    if method && TIMEOUT_CALLS.iter().any(|call| call.as_bytes() == name) && plain_wait_receiver(lead) {
        return match name {
            b"recv_timeout" | b"recv_deadline" => Some(WaitValue::Result),
            b"timeout" => None,
            _ => Some(WaitValue::CondvarResult),
        };
    }
    if method || clock.paused {
        return None;
    }
    let path = norm(lead);
    let at = wait_source_offset(clock.code, name);
    if path.is_empty()
        && clock.body.is_some_and(|(open, close)| {
            std::str::from_utf8(name).is_ok_and(|name| shadow_binding(&clock.code[open..=close], name, at - open).is_some())
        })
    {
        return None;
    }
    let import = if path.is_empty() {
        time_import_at(at, clock.imports, clock.modules, "timeout", name)
    } else if name == b"timeout" {
        time_module_qualifier(path.as_bytes()).and_then(|name| time_import_at(at, clock.imports, clock.modules, "", name))
    } else {
        None
    };
    if let Some(import) = import {
        if !import.tokio {
            return None;
        }
        clock.import_spans.borrow_mut().extend_from_slice(&import.sources);
        return Some(WaitValue::Future);
    }
    let bare = path.is_empty() && clock.bare_timeout_is_tokio;
    let explicit = matches!(path.as_str(), "tokio::time::" | "::tokio::time::");
    (name == b"timeout" && (bare || explicit)).then_some(WaitValue::Future)
}

/// Whether a method head contains a receiver chain with no operators outside delimiters.
fn plain_wait_receiver(head: &[u8]) -> bool {
    let mut at = 0;
    while at < head.len() {
        let next = skip_turbofish(head, at);
        at = if next != at {
            next
        } else if matches!(head[at], b'(' | b'[' | b'{') {
            let Some(close) = matching(head, at) else { return false };
            close + 1
        } else if is_ident(head[at]) || head[at].is_ascii_whitespace() || matches!(head[at], b'.' | b':') {
            at + 1
        } else {
            return false;
        };
    }
    true
}

/// The enclosing block's opening brace and the start of the statement that opens it.
fn enclosing_block(m: &[u8], at: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let open = (0..at).rev().find(|&j| match m[j] {
        b'}' => {
            depth += 1;
            false
        }
        b'{' if depth == 0 => true,
        b'{' => {
            depth -= 1;
            false
        }
        _ => false,
    })?;
    // The statement that opens the block starts after the last `;`, `{` or `}` outside brackets, so
    // a condition such as `json!({}) != 1` stays whole. A block in the condition (`while { … } {`)
    // belongs to the statement too.
    let mut nest = 0usize;
    let mut j = open;
    let start = loop {
        let Some(k) = j.checked_sub(1) else { break 0 };
        j = k;
        match m[j] {
            b')' | b']' => nest += 1,
            b'}' if nest > 0 => nest += 1,
            b'(' | b'[' => nest = nest.saturating_sub(1),
            b'{' if nest > 0 => nest -= 1,
            b'}' => match opening_brace(m, j).filter(|&o| condition_block(&m[..o])) {
                Some(o) => j = o,
                None => break j + 1,
            },
            b';' if nest == 0 => break j + 1,
            b'{' => break j + 1,
            _ => {}
        }
    };
    Some((open, start))
}

/// The `{` that the `}` at `close` closes.
fn opening_brace(m: &[u8], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    (0..close).rev().find(|&j| match m[j] {
        b'}' => {
            depth += 1;
            false
        }
        b'{' if depth == 0 => true,
        b'{' => {
            depth -= 1;
            false
        }
        _ => false,
    })
}

/// Whether a block whose `{` follows `before` is an operand in a condition: it follows `while`,
/// `if`, `match`, `&&`, `||`, `!` or a comparison.
fn condition_block(before: &[u8]) -> bool {
    let before = before.trim_ascii_end();
    let keyword = |w: &[u8]| before.ends_with(w) && !before.len().checked_sub(w.len() + 1).is_some_and(|j| is_ident(before[j]));
    // A `!` after a name is a macro's (`m! { … }`), not a negation.
    let not = before.strip_suffix(b"!").is_some_and(|b| !b.trim_ascii_end().last().copied().is_some_and(is_ident));
    // `||` after an operand is an `or`; after `(`, `,`, `=`, `move` or `return` it starts a closure.
    let or = before.strip_suffix(b"||").map(<[u8]>::trim_ascii_end).is_some_and(|b| {
        let ends_word = |w: &[u8]| b.ends_with(w) && !b.len().checked_sub(w.len() + 1).is_some_and(|j| is_ident(b[j]));
        b.last().copied().is_some_and(|c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'?')) && !ends_word(b"move") && !ends_word(b"return")
    });
    // A comparison or shift has a space before `<` or `>` (`0 < { … }`); a generic (`Option<u8> {`),
    // `->` and `=>` do not.
    let angles = before.iter().rev().take_while(|&&c| c == b'<' || c == b'>').count();
    let compares = (1..=2).contains(&angles) && before.len().checked_sub(angles + 1).is_some_and(|j| before[j].is_ascii_whitespace());
    keyword(b"while") || keyword(b"if") || keyword(b"match") || before.ends_with(b"&&") || or || not || compares || before.ends_with(b"=")
}

/// `head` without a leading loop label (`'outer:`).
fn strip_label(head: &[u8]) -> &[u8] {
    if head.first() == Some(&b'\'') {
        let n = 1 + head[1..].iter().take_while(|&&c| is_ident(c)).count();
        if let Some(rest) = head[n..].trim_ascii_start().strip_prefix(b":") {
            return rest.trim_ascii_start();
        }
    }
    head
}

/// Whether `head` opens the body of a closure without parameters: `|| {`, or `|| -> T {` with a return type.
fn closure_head(head: &[u8]) -> bool {
    head.ends_with(b"||") || head.windows(2).rposition(|w| w == b"||").is_some_and(|p| head[p + 2..].trim_ascii_start().starts_with(b"->"))
}

/// Keywords that cannot be a path segment before `spawn`, such as the `return` of `return ::std::thread::spawn(…);`.
const NOT_PATH: &[&[u8]] = &[
    b"return", b"break", b"yield", b"let", b"else", b"in", b"as", b"move", b"match", b"if", b"while", b"loop", b"for", b"box", b"unsafe", b"async",
    b"await", b"const", b"static", b"mut", b"ref", b"dyn", b"impl",
];

/// The block that decides whether the sleep at `at` waits: the nearest `while` or `loop`, or the
/// nearest closure without parameters, around it.
struct WaitBlock {
    open: usize,
    start: usize,
    /// The walk passed a block other than an `if`, `else`, `match` or match arm, such as a `let`
    /// initializer. Only a closure exempts the sleep then.
    through_other: bool,
}

/// The [`WaitBlock`] around `at`. The walk stops at a function.
fn wait_block(m: &[u8], at: usize) -> Option<WaitBlock> {
    let mut at = at;
    let mut through_other = false;
    loop {
        let (open, start) = enclosing_block(m, at)?;
        let head = m[start..open].trim_ascii();
        let labeled = strip_label(head);
        let keyword = |w: &[u8]| head.starts_with(w) && !head.get(w.len()).copied().is_some_and(is_ident);
        let starts_while = labeled.starts_with(b"while") && !labeled.get(5).copied().is_some_and(is_ident);
        // A `loop` can be the value of a `let` (`let p = loop { … };`), so it ends the head.
        let ends_loop = labeled.ends_with(b"loop") && !labeled.len().checked_sub(5).is_some_and(|j| is_ident(labeled[j]));
        if starts_while || ends_loop || closure_head(head) {
            return Some(WaitBlock { open, start, through_other });
        }
        if !words(head, b"fn", 0, head.len()).is_empty() {
            return None;
        }
        if !head.is_empty() && !keyword(b"if") && !keyword(b"else") && !keyword(b"match") && !head.ends_with(b"=>") {
            through_other = true;
        }
        at = open;
    }
}

/// Whether the `while` loop with head `head` counts its own passes: its condition compares a name
/// with `<`, `<=`, `>`, `>=` or `!=` and nothing else, and its body adds to or subtracts from it.
fn counted_while(m: &[u8], head: &[u8], open: usize, close: usize) -> bool {
    let Some(cond) = head.strip_prefix(b"while") else { return false };
    let cond = cond.trim_ascii_start();
    let n = cond.iter().take_while(|&&c| is_ident(c)).count();
    if n == 0 || cond[0].is_ascii_digit() || cond.windows(2).any(|w| w == b"&&" || w == b"||") {
        return false;
    }
    let op = cond[n..].trim_ascii_start();
    let compares = (op.starts_with(b"<") && !op.starts_with(b"<<")) || (op.starts_with(b">") && !op.starts_with(b">>")) || op.starts_with(b"!=");
    let name = &cond[..n];
    compares
        && words(m, name, open, close).into_iter().any(|w| {
            let after = skip_ws(m, w + n);
            if matches!(m.get(after..after + 2), Some(b"+=" | b"-=")) {
                return true;
            }
            // `n = n + 1` or `n = n - 1`.
            if m.get(after) != Some(&b'=') || m.get(after + 1) == Some(&b'=') {
                return false;
            }
            let value = skip_ws(m, after + 1);
            m.get(value..value + n) == Some(name)
                && !m.get(value + n).copied().is_some_and(is_ident)
                && matches!(m.get(skip_ws(m, value + n)), Some(b'+' | b'-'))
        })
}

/// Whether the sleep at `at` is the pause of a loop that checks a condition, or the delay of a
/// spawned thread's fallback release. A `while` or `loop` around it polls when its condition or
/// body calls a function or method other than [`TIME_CALLS`] and [`PASS_THROUGH_CALLS`] (a
/// flag's `load`, a `poll`, a progress read). A macro such as `println!`, a call inside the
/// arguments of `stringify!`, of a [`LOG_MACROS`] macro or of the sleep itself, a nested `fn` name
/// and the calls in its body, and `Duration::new` do not count. A closure passed directly to a `thread::spawn` call whose
/// handle is dropped runs beside the test, which does not wait for it. In `while n < bound` with
/// `n += 1`, `n -= 1`, `n = n + 1` or `n = n - 1` in the body, the loop counts its own passes, so
/// only calls in the body count.
fn polls_or_releases(m: &[u8], at: usize, imports: Imports) -> bool {
    if let Some((name, end)) = expression_closure_call(m, at) {
        return &m[name..end] == b"spawn" && dropped_spawn(m, name, imports);
    }
    let Some(WaitBlock { open, start, through_other }) = wait_block(m, at) else { return false };
    let head = m[start..open].trim_ascii();
    if closure_head(head) {
        return closure_spawn(m, start, open).is_some_and(|s| dropped_spawn(m, s, imports));
    }
    // A sleep inside another block, such as a `let` initializer, in the loop is reported.
    if through_other {
        return false;
    }
    let close = matching(m, open).unwrap_or(m.len());
    let from = if counted_while(m, strip_label(head), open, close) { open } else { start };
    let found = calls_at(m, from, close);
    // The arguments of `stringify!`, of a logging macro and of a sleep are not polling work.
    let skipped: Vec<(usize, usize)> = found
        .iter()
        .filter(|(_, name, _)| name == "stringify!" || name == "sleep" || LOG_MACROS.contains(&name.as_str()))
        .filter_map(|(p, name, _)| {
            if name.ends_with('!') {
                macro_args(m, *p)
            } else {
                let o = skip_ws(m, p + name.len());
                matching(m, o).map(|c| (o, c))
            }
        })
        .collect();
    let before = |p: usize| m[..p].trim_ascii_end();
    // `new` builds a time only as `Duration::new`, with `Duration` as a whole path segment.
    let duration_new = |p: usize| {
        before(p)
            .strip_suffix(b"::")
            .map(<[u8]>::trim_ascii_end)
            .is_some_and(|q| q.ends_with(b"Duration") && !q.len().checked_sub(9).is_some_and(|j| is_ident(q[j])))
    };
    // A nested `fn` item's name is a declaration, not a call.
    let declared = |p: usize| {
        let b = before(p);
        b.ends_with(b"fn") && !b.len().checked_sub(3).is_some_and(|j| is_ident(b[j]))
    };
    // A nested `fn` item runs only where something calls it, so its signature and body do not poll.
    let items: Vec<(usize, usize)> = words(m, b"fn", from, close).into_iter().filter_map(|kw| fn_item_span(m, kw, close)).collect();
    found.iter().any(|&(p, ref name, method)| {
        !name.ends_with('!')
            && !TIME_CALLS.contains(&name.as_str())
            && !PASS_THROUGH_CALLS.contains(&name.as_str())
            && !skipped.iter().any(|&(o, c)| o < p && p < c)
            && !items.iter().any(|&(o, c)| o < p && p < c)
            && !(name == "new" && !method && duration_new(p))
            && !(!method && declared(p))
    })
}

/// The span of the `fn` item whose keyword is at `kw`, from the keyword to the brace that closes
/// its body, when that brace comes before `to`: the name, any generic parameters (`<F: Fn(u8)>`),
/// the parameter list, the return type and the body. `None` for a `fn` pointer type (`fn(u8)`) or a
/// declaration without a body.
fn fn_item_span(m: &[u8], kw: usize, to: usize) -> Option<(usize, usize)> {
    // Non-ASCII letters (`vérifier`) are part of the name.
    let (name, name_end) = name_at(m, kw + 2);
    let name_end = name_end.min(to);
    if name_end <= name {
        return None;
    }
    let mut i = skip_ws(m, name_end);
    if m.get(i) == Some(&b'<') {
        let mut depth = 0usize;
        while i < to {
            match m[i] {
                b'<' => depth += 1,
                b'>' if m[i - 1] != b'-' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'(' | b'[' | b'{' => i = matching(m, i)?,
                _ => {}
            }
            i += 1;
        }
        i = skip_ws(m, i + 1);
    }
    if m.get(i) != Some(&b'(') {
        return None;
    }
    let open = body_open(m, matching(m, i)? + 1).filter(|&open| open < to)?;
    let close = matching(m, open)?;
    (close < to).then_some((kw, close))
}

/// The start of the name of the `spawn(…)` call that takes the closure whose head is `m[start..open]`
/// as its argument directly (`spawn(|| {`, `spawn(move || {`), not through another call such as
/// `spawn(prepare(|| {`.
fn closure_spawn(m: &[u8], start: usize, open: usize) -> Option<usize> {
    let head = &m[start..open];
    words(head, b"spawn", 0, head.len()).into_iter().rev().find_map(|s| {
        let paren = skip_ws(head, s + "spawn".len());
        if head.get(paren) != Some(&b'(') {
            return None;
        }
        let arg = head[paren + 1..].trim_ascii_start();
        let arg = match arg.strip_prefix(b"move") {
            Some(rest) if !rest.first().copied().is_some_and(is_ident) => rest.trim_ascii_start(),
            _ => arg,
        };
        arg.starts_with(b"||").then_some(start + s)
    })
}

/// The offset of the `;` that ends the statement holding the `spawn(…)` call whose name starts at
/// `at`, so an edit that keeps or joins the handle (`).join().unwrap();`) falls in the hit's span.
fn spawn_statement_end(m: &[u8], at: usize) -> Option<usize> {
    let close = matching(m, skip_ws(m, at + "spawn".len()))?;
    Some(statement_end(m, close + 1).min(m.len().saturating_sub(1)))
}

/// For a sleep that is the whole body of a closure without braces (`spawn(|| thread::sleep(D))`),
/// the start and end of the name of the call that takes the closure.
fn expression_closure_call(m: &[u8], at: usize) -> Option<(usize, usize)> {
    // The `(` of the call, or the `,` before the argument, that starts the argument holding `at`.
    let argument_start = |from: usize, comma: bool| {
        let mut depth = 0usize;
        let mut j = from;
        loop {
            j = j.checked_sub(1)?;
            match m[j] {
                b')' | b']' | b'}' => depth += 1,
                b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
                b'(' if depth == 0 => return Some(j),
                b',' if depth == 0 && comma => return Some(j),
                b'[' | b'{' | b';' if depth == 0 => return None,
                _ => {}
            }
        }
    };
    let stop = argument_start(at, true)?;
    let arg = m[stop + 1..at].trim_ascii();
    let arg = match arg.strip_prefix(b"move") {
        Some(rest) if !rest.first().copied().is_some_and(is_ident) => rest.trim_ascii_start(),
        _ => arg,
    };
    let params = arg.strip_prefix(b"|")?;
    let body = &params[params.iter().position(|&c| c == b'|')? + 1..];
    if !body.iter().all(|&c| is_ident(c) || c == b':' || c.is_ascii_whitespace()) {
        return None;
    }
    let paren = if m[stop] == b'(' { stop } else { argument_start(stop, false)? };
    let end = m[..paren].trim_ascii_end().len();
    let name = m[..end].iter().rposition(|&c| !is_ident(c)).map_or(0, |j| j + 1);
    (name < end).then_some((name, end))
}

/// Whether the `spawn(…)` call whose name starts at `at` starts a thread and drops its handle.
/// The call is the whole statement: `std::thread::` before it (or `thread::` where a `use` binds
/// `thread` to `std::thread`, or no path where a `use` brings in `std::thread::spawn`) and a `;` after
/// it. A `let`, an assignment, an argument or a chained `.join()` keeps the handle, and a test
/// that joins it waits for the sleep.
fn dropped_spawn(m: &[u8], at: usize, imports: Imports) -> bool {
    let from = m[..at].iter().rposition(|&c| !(is_ident(c) || c == b':' || c.is_ascii_whitespace())).map_or(0, |j| j + 1);
    if !matches!(m[..from].last().copied(), None | Some(b';' | b'{' | b'}')) {
        return false;
    }
    let path = m[from..at].trim_ascii();
    let path = path.strip_prefix(b"::").map_or(path, <[u8]>::trim_ascii_start);
    let mut segments: Vec<&[u8]> = vec![];
    let mut i = 0;
    while i < path.len() {
        if !is_ident(path[i]) || path[i].is_ascii_digit() {
            return false;
        }
        let segment = i;
        while i < path.len() && is_ident(path[i]) {
            i += 1;
        }
        let last = &path[segment..i];
        if NOT_PATH.contains(&last) {
            return false;
        }
        segments.push(last);
        i = skip_ws(path, i);
        if path.get(i..i + 2) != Some(&b"::"[..]) {
            return false;
        }
        i = skip_ws(path, i + 2);
    }
    // A `thread::` path names the standard library's module only where a `use` binds it.
    let thread = match segments[..] {
        [] => imports.spawn,
        [b"thread"] => imports.thread,
        [b"std", b"thread"] => true,
        _ => false,
    };
    let paren = skip_ws(m, at + "spawn".len());
    thread && matching(m, paren).is_some_and(|close| m.get(skip_ws(m, close + 1)) == Some(&b';'))
}

fn reads_source_hits(file: &File) -> Vec<Hit> {
    if SOURCE_AUDITS.contains(&file.path) {
        return vec![];
    }
    let m = &file.m;
    // The source with comments blanked and literals kept: a path in a comment is not read.
    let code = mask_parts(&String::from_utf8_lossy(file.src), true, false);
    let mut out = vec![];
    let words_and_notes = [
        (&b"include_str"[..], "includes a .rs file as text"),
        (&b"ends_with"[..], "keeps files ending in .rs"),
        (&b"read_to_string"[..], "reads a .rs file as text"),
    ];
    for (word, note) in words_and_notes {
        for at in words(m, word, 0, m.len()).into_iter().filter(|&at| in_regions(&file.regions, at)) {
            let open = skip_ws(m, at + word.len() + usize::from(m.get(at + word.len()) == Some(&b'!')));
            let Some(close) = (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten() else { continue };
            let arg = norm(&code[open + 1..close]);
            // An ordinary or raw string literal: `".rs"`, `r".rs"`, `r#"…/lib.rs"#`.
            let raw = arg.strip_prefix('r').map(|a| a.trim_matches('#')).filter(|a| a.starts_with('"'));
            let literal = raw.unwrap_or(&arg);
            let rs = match word {
                // A suffix check alone may test a generated name; it counts when it selects files
                // from a listing, its function reads a file or stream, or its function calls a
                // function defined in this file whose body reads one, with any arguments.
                b"ends_with" => literal == "\".rs\"" && (selects(m, at) || reads_checked(file, at)),
                // The final path step names the file read: the last literal of `root.join("src/lib.rs")`
                // or `concat!(…, "/x.rs")`, but not `root.join("fixtures.rs").join("data.json")`; the
                // extension of a final `.with_extension("json")`. A final step whose argument is not a
                // literal (`.join(name)`, `.with_extension(ext)`) names an unknown file. Only steps on
                // the outer path count: a `.join` inside another step's argument does not.
                b"read_to_string" => {
                    // Grouping around the whole argument hides no step: `(root.join(…))`.
                    let arg = ungroup(arg.strip_suffix(',').unwrap_or(&arg));
                    let step = |s: &'static str| {
                        rfind_outer(arg, s).and_then(|at| matching(arg.as_bytes(), at + s.len() - 1).map(|close| (at, s, &arg[at + s.len()..close])))
                    };
                    match [".join(", ".with_file_name(", ".with_extension("].map(step).into_iter().flatten().max_by_key(|&(at, _, _)| at) {
                        Some((_, ".with_extension(", ext)) => file_literal(ext) == Some("\"rs\""),
                        Some((_, _, last)) => file_literal(last).is_some_and(|l| l.ends_with(".rs\"")),
                        None => file_literal(arg).is_some_and(|l| l.ends_with(".rs\"")),
                    }
                }
                _ => arg.trim_end_matches('#').ends_with(".rs\""),
            };
            if rs {
                let mut hit = file.hit(at, Rule::ReadsSource, file.test_at(at), note.into());
                // The span runs through the argument, so a change to a path on a later line counts.
                hit.last = file.lines.of(close);
                out.push(hit);
            }
        }
    }
    out
}

/// Words that name a file listing in an iterator chain or a loop source.
const LISTINGS: &[&str] = &["read_dir", "files", "listing", "walk", "walkdir", "glob", "entries", "paths", "sources"];

/// Whether `text` names a listing ([`LISTINGS`]), as a whole word or as the end of one (`rust_files`).
fn names_listing(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| LISTINGS.iter().any(|l| w == *l || w.ends_with(&format!("_{l}"))))
}

/// Whether the call at `at` picks entries out of a listing: it sits in the closure of a `filter`,
/// `filter_map`, `find`, `any`, `all`, `position` or `retain` call on an iterator whose chain names
/// a listing (`read_dir`, `files`, `listing`, `walk` and the like), or in the body of a `for` loop
/// over one.
fn selects(m: &[u8], at: usize) -> bool {
    const PICKS: &[&[u8]] = &[b"filter", b"filter_map", b"find", b"find_map", b"any", b"all", b"position", b"retain"];
    let in_loop = words(m, b"for", 0, at).into_iter().any(|f| {
        let Some(&kw) = words(m, b"in", f, at).first() else { return false };
        loop_open(m, kw + 2, at)
            .is_some_and(|open| matching(m, open).is_none_or(|close| close > at) && names_listing(&String::from_utf8_lossy(&m[kw + 2..open])))
    });
    // The parentheses that enclose `at`, innermost first.
    let mut depth = 0usize;
    let mut enclosing = m[..at].iter().enumerate().rev().filter_map(move |(i, &c)| match c {
        b')' => {
            depth += 1;
            None
        }
        b'(' if depth > 0 => {
            depth -= 1;
            None
        }
        b'(' => Some(i),
        _ => None,
    });
    in_loop
        || enclosing.any(|open| {
            let head = m[..open].trim_ascii_end();
            let name = head.iter().rev().take_while(|&&c| is_ident(c)).count();
            if !PICKS.contains(&&head[head.len() - name..]) {
                return false;
            }
            // The receiver chain: back from the pick to the start of its statement.
            let start = head[..head.len() - name].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}' | b'=')).map_or(0, |p| p + 1);
            names_listing(&String::from_utf8_lossy(&head[start..head.len() - name]))
        })
}

/// File and stream reading calls, including directory listings and file opens.
const READS: &[&[u8]] = &[b"read_to_string", b"read_to_end", b"read_dir", b"include_str", b"read", b"open"];

/// The argument spans `(open, close)` of the reading calls anywhere in the file.
fn read_calls(file: &File) -> Vec<(usize, usize)> {
    let m = &file.m;
    let mut out = vec![];
    for w in READS {
        for p in words(m, w, 0, m.len()) {
            // `fn read(…)` declares a function; it does not read.
            if (*w == b"open" && !norm(&m[..p]).ends_with("File::")) || m[..p].trim_ascii_end().ends_with(b"fn") {
                continue;
            }
            let next = skip_ws(m, p + w.len());
            let next = if m.get(next) == Some(&b'!') { skip_ws(m, next + 1) } else { skip_ws(m, skip_turbofish(m, next)) };
            if m.get(next) == Some(&b'(')
                && let Some(close) = matching(m, next)
            {
                out.push((next, close));
            }
        }
    }
    out
}

/// Whether the function containing the `.ends_with` check reads a file or stream, or calls a
/// function defined in this file whose body reads one, regardless of the receiver or arguments.
fn reads_checked(file: &File, at: usize) -> bool {
    let m = &file.m;
    let reads = read_calls(file);
    // The function around the check (the test, or a helper).
    let scope = words(m, b"fn", 0, at)
        .into_iter()
        .rev()
        .find_map(|f| {
            let body = f + m[f..at].iter().position(|&c| c == b'{')?;
            matching(m, body).filter(|&end| end > at).map(|end| (body, end))
        })
        .or_else(|| file.regions.iter().copied().find(|&(from, to)| from <= at && at < to));
    let Some((from, to)) = scope else { return false };
    if reads.iter().any(|&(open, _)| from < open && open < to) {
        return true;
    }
    // Functions whose body holds a reading call and whose name is called in this scope.
    words(m, b"fn", 0, m.len()).into_iter().any(|f| {
        let name_at = skip_ws(m, f + 2);
        let name_len = m[name_at..].iter().take_while(|&&c| is_ident(c)).count();
        let Some(body) = m[name_at..].iter().position(|&c| c == b'{' || c == b';').map(|p| name_at + p).filter(|&b| m[b] == b'{') else {
            return false;
        };
        let Some(end) = matching(m, body) else { return false };
        name_len > 0
            && reads.iter().any(|&(open, _)| open > body && open < end)
            && words(m, &m[name_at..name_at + name_len], from, to).into_iter().any(|c| {
                let open = skip_turbofish(m, skip_ws(m, c + name_len));
                c != name_at && m.get(open) == Some(&b'(')
            })
    })
}

/// The offset of the last `pat` in `expr` outside every bracket and string literal.
fn rfind_outer(expr: &str, pat: &str) -> Option<usize> {
    let b = expr.as_bytes();
    let (mut depth, mut in_str, mut found) = (0usize, false, None);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else {
            if depth == 0 && b[i..].starts_with(pat.as_bytes()) {
                found = Some(i);
            }
            match c {
                b'"' if !(i > 0 && b[i - 1] == b'\'' && b.get(i + 1) == Some(&b'\'')) => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        i += 1;
    }
    found
}

/// The offset of the `)` that closes the `(` at `open` in `expr`, skipping string literals.
fn outer_close(expr: &str, open: usize) -> Option<usize> {
    let b = expr.as_bytes();
    let (mut depth, mut in_str) = (0usize, false);
    let mut i = open;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else {
            match c {
                b'"' if !(i > 0 && b[i - 1] == b'\'' && b.get(i + 1) == Some(&b'\'')) => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// A whitespace-free expression without the references and parentheses around all of it:
/// `&(root.join("a"))` gives `root.join("a")`.
fn ungroup(mut expr: &str) -> &str {
    loop {
        let inner = expr.trim_start_matches('&');
        match inner.strip_prefix('(') {
            Some(_) if outer_close(inner, 0) == Some(inner.len() - 1) => expr = &inner[1..inner.len() - 1],
            _ => return inner,
        }
    }
}

/// `s` when it is one complete ordinary string literal (`"a.rs"`, not `"a"+"b"`), or the body of
/// one complete raw string literal in quotes (`r#"a.rs"#` gives `"a.rs"`).
fn whole_literal(s: &str) -> Option<&str> {
    if s.starts_with('"') {
        return (s.len() > 1 && string_end(s.as_bytes(), 1) == s.len() && s.ends_with('"')).then_some(s);
    }
    let rest = s.strip_prefix('r')?;
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    raw_literal_body(rest).map(|_| &rest[hashes..rest.len() - hashes])
}

/// The literal that names the file of a whitespace-free path expression, quotes included: one
/// complete string literal, the file literal of a `format!`-family or `concat!` call
/// ([`last_literal`]), or the same inside `Path::new(…)` or `PathBuf::from(…)`. `None` for any
/// other expression: `"data.json".trim_end_matches(".rs")` names `data.json`, not its last literal.
fn file_literal(expr: &str) -> Option<&str> {
    let e = ungroup(expr.strip_suffix(',').unwrap_or(expr));
    if let Some(l) = whole_literal(e) {
        return Some(l);
    }
    let open = e.find('(')?;
    if outer_close(e, open) != Some(e.len() - 1) {
        return None;
    }
    let head = e[..open].trim_start_matches("std::").trim_start_matches("path::");
    match head {
        "format!" | "format_args!" | "concat!" => last_literal(e),
        "Path::new" | "PathBuf::from" => file_literal(&e[open + 1..e.len() - 1]),
        _ => None,
    }
}

/// The last string literal in a (whitespace-free) expression, quotes included. Inside a
/// `format!`-family call, an argument is not the file name, so the format string is returned
/// instead: `format!("fixtures/{}.txt", "lib.rs")` names a `.txt` file.
fn last_literal(arg: &str) -> Option<&str> {
    let close = arg.rfind('"')?;
    let open = arg[..close].rfind('"')?;
    let b = arg.as_bytes();
    let mut depth = 0usize;
    for i in (0..open).rev() {
        match b[i] {
            b')' => depth += 1,
            b'(' if depth > 0 => depth -= 1,
            b'(' => {
                let head = arg[..i].strip_suffix('!').unwrap_or("");
                let name = head.rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next().unwrap_or("");
                if matches!(name, "format" | "format_args") {
                    let first = arg[i + 1..].strip_prefix('"')?;
                    let end = first.find('"')?;
                    return Some(&arg[i + 1..i + 2 + end + 1]);
                }
            }
            _ => {}
        }
    }
    Some(&arg[open..=close])
}

// ---- Mirrors, echoes, never-run tests and exact pixels ----

/// Names a `mirror` comparison may call on both sides: builders, conversions and accessors.
const MIRROR_NEUTRAL: &[&str] = &[
    "new",
    "from",
    "into",
    "default",
    "clone",
    "to_string",
    "to_owned",
    "to_vec",
    "iter",
    "into_iter",
    "collect",
    "unwrap",
    "expect",
    "len",
    "get",
    "as_str",
    "as_ref",
    "as_slice",
    "format",
    "vec",
    "Some",
    "Ok",
    "Err",
    "Box",
    "String",
    "Vec",
    "map",
    "cloned",
    "copied",
];

/// The function a whitespace-free operand starts by calling, with its path: `f` in `f(x).g()`,
/// `Kind::parse` in `Kind::parse(s)`. A method call on a value (`doc.node(id)`) is not one: two reads of the same
/// accessor compare two different things.
fn head_call(op: &str) -> Option<&str> {
    let b = op.as_bytes();
    let mut i = 0;
    loop {
        let end = i + b.get(i..)?.iter().take_while(|&&c| is_ident(c)).count();
        if end == i || b[i].is_ascii_digit() {
            return None;
        }
        match b.get(end) {
            Some(b':') if b.get(end + 1) == Some(&b':') => i = end + 2,
            Some(b'(') => return Some(&op[..end]),
            _ => return None,
        }
    }
}

/// The offset of the first top-level `+`, `-`, `*` or `/` in a whitespace-free operand.
fn first_arithmetic(op: &str) -> Option<usize> {
    ["+", "-", "*", "/"].iter().flat_map(|o| top_level_at(op, o)).min()
}

/// The whitespace-free source text of the arguments of the call an operand starts with, read from
/// `code` (the source with comments blanked and string literals kept), so a comment beside a key
/// is not part of it.
fn head_args(f: &File, code: &[u8], (from, to): (usize, usize)) -> Option<Vec<String>> {
    let open = from + f.m.get(from..to)?.iter().position(|&c| c == b'(')?;
    let close = matching(&f.m, open)?;
    Some(split_args(&f.m, open + 1, close).into_iter().map(|(a, b)| norm_outside_literals(code.get(a..b).unwrap_or(&f.src[a..b]))).collect())
}

/// [`norm`] that keeps whitespace inside string literals: `"A B"` and `"AB"` are different keys.
fn norm_outside_literals(b: &[u8]) -> String {
    let mut out = Vec::with_capacity(b.len());
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == b'\\' {
                if let Some(&n) = b.get(i + 1) {
                    out.push(n);
                    i += 1;
                }
            } else if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' && !(i > 0 && b[i - 1] == b'\'' && b.get(i + 1) == Some(&b'\'')) {
            in_str = true;
            out.push(c);
        } else if c == b'r' && !(i > 0 && is_ident(b[i - 1])) && matches!(b[i + 1..].iter().find(|&&h| h != b'#'), Some(b'"')) {
            // A raw literal runs to its own closing delimiter: the `"` in `r#"A" B"#` does not end it.
            let mut sink = vec![];
            let end = after_ident(b, &mut sink, i, false);
            out.extend_from_slice(&b[i..end]);
            i = end;
            continue;
        } else if !c.is_ascii_whitespace() {
            out.push(c);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The contents of a complete raw string literal written after its `r`: `"a"` and `#"a"#` give `a`,
/// and `#""a""#` gives `"a"`. `None` when `s` is not one whole literal.
fn raw_literal_body(s: &str) -> Option<&str> {
    let hashes = s.len() - s.trim_start_matches('#').len();
    let close = format!("\"{}", "#".repeat(hashes));
    let body = s[hashes..].strip_prefix('"')?.strip_suffix(close.as_str())?;
    (!body.contains(close.as_str())).then_some(body)
}

/// An argument that names an entry rather than a quantity: a string or integer literal, or a local,
/// field or indexed element (`"Swatches"`, `3`, `&doc`, `front[0]`).
fn key_like(arg: &str) -> bool {
    let arg = arg.trim_start_matches("&mut").trim_start_matches('&');
    match arg.as_bytes().first() {
        Some(b'"') => whole_literal(arg).is_some(),
        Some(b'r') if arg[1..].starts_with(['"', '#']) => raw_literal_body(&arg[1..]).is_some(),
        Some(c) if c.is_ascii_digit() => arg.bytes().all(|c| c.is_ascii_digit() || c == b'_'),
        Some(_) => arg.bytes().all(|c| is_ident(c) || matches!(c, b'.' | b'[' | b']' | b':')),
        None => false,
    }
}

/// `assert_eq!(f(a), f(b) <op> …)`: the expected side derives its value from a second call of the
/// same function with arithmetic, so a fault in `f` can move both sides together. Identical sides
/// are `self-compare`'s. Left out: the same arithmetic on both sides (`f(a) * v == f(b) * v`
/// checks that two inputs agree, as a periodicity check does), and two reads at different entries
/// (`at("B") == at("A") + 1`, `bounds(&s, copy) == bounds(&s, id) + dv`), which relate two entries.
fn mirrors(v: &View) -> Vec<Hit> {
    let code = std::cell::OnceCell::new();
    v.asserts
        .iter()
        .filter(|a| a.name.ends_with("_eq"))
        .filter_map(|a| {
            let (lr, rr) = (*a.args.first()?, *a.args.get(1)?);
            let (l, r) = (norm(&v.file.m[lr.0..lr.1]), norm(&v.file.m[rr.0..rr.1]));
            let (l, r) = (l.trim_start_matches('&'), r.trim_start_matches('&'));
            let name = head_call(l)?;
            // Two calls compared as they are check that two inputs agree, which is a real check.
            // Arithmetic on exactly one side, in either order, derives that side from the other call.
            let derived = match (first_arithmetic(l), first_arithmetic(r)) {
                (None, None) => false,
                (Some(i), Some(j)) => l[i..] != r[j..],
                _ => true,
            };
            let last = name.rsplit("::").next().unwrap_or(name);
            if l == r || !derived || head_call(r) != Some(name) || MIRROR_NEUTRAL.contains(&last) {
                return None;
            }
            let code: &Vec<u8> = code.get_or_init(|| mask_parts(&String::from_utf8_lossy(v.file.src), true, false));
            let (la, ra) = (head_args(v.file, code, lr)?, head_args(v.file, code, rr)?);
            let mut differing = la.iter().zip(&ra).filter(|(x, y)| x != y).peekable();
            let entries = la.len() == ra.len() && differing.peek().is_some() && differing.all(|(x, y)| key_like(x) && key_like(y));
            (!entries).then(|| v.hit_through(a.at, rr, Rule::Mirror, format!("{}! calls `{name}` on both sides", a.name)))
        })
        .collect()
}

/// Methods that inspect a fixture container without running its elements' code.
const FIXTURE_READS: &[&str] = &["len", "is_empty", "as_str", "as_ref", "as_slice"];

/// Methods that can run element code and are inert only when the fixture holds no user values.
/// `into` is not one: its target can be any type with a `From` impl.
const FIXTURE_CONVERSIONS: &[&str] = &["clone", "to_string", "to_owned", "to_vec"];

/// Capitalized names from the standard library that an operand may build or read without reaching
/// code under test.
const STD_TYPES: &[&str] = &["Some", "None", "Ok", "Err", "Box", "String", "Vec", "Option", "Result"];

/// Lowercase names that are types or keywords, not locals.
const PLAIN_NAMES: &[&str] = &[
    "true", "false", "as", "f32", "f64", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "bool", "char",
    "str",
];

fn screaming_or_camel(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
}

/// Whether a name is a capitalized type, struct or enum of the code under test: `Input`, `Kind`, not
/// an all-capitals constant (`MAX_ZOOM`) or one of [`STD_TYPES`].
fn user_type(name: &str) -> bool {
    screaming_or_camel(name) && name.bytes().any(|c| c.is_ascii_lowercase()) && !STD_TYPES.contains(&name)
}

/// Looks up a local at a position: for a local whose reaching binding is inert there, whether its
/// value is a [`user_value`], its initializer and the position of its binding.
type LocalAt<'a> = dyn Fn(&str, usize) -> Option<(bool, String, usize)> + 'a;

/// Whether a (whitespace-free, masked) operand reads only literals, constants, enum variants and the
/// test's own locals bound to such values: `Some((reads_local, user))`, where `reads_local` says
/// whether it reads such a local and `user` whether its value is one of a [`user_type`]
/// ([`user_value`]); `None` when it calls or reads anything else. A method on a user value can run
/// its own implementation. A [`FIXTURE_READS`] method on a container of user values is inert, but
/// a [`FIXTURE_CONVERSIONS`] method on that container can run element code.
/// Arithmetic and bitwise operators on user values can also run their implementations.
/// `local` gives, for a local whose reaching binding is inert at a position, its `user`, initializer
/// and binding position.
fn inert(op: &str, pos: usize, local: &LocalAt) -> Option<(bool, bool)> {
    let b = op.as_bytes();
    // Non-ASCII letters (`数`) are part of a name; their UTF-8 bytes are all 0x80 or above.
    let ident = |c: u8| is_ident(c) || c >= 0x80;
    let mut reads_local = false;
    // Where the path that ends at the current name starts: `Vec` in `Vec::<u8>::new`.
    let mut path_start = 0;
    let mut i = 0;
    while i < b.len() {
        if fixture_operator_runs(op, i, pos, local) {
            return None;
        }
        if !ident(b[i]) || b[i].is_ascii_digit() || (i > 0 && ident(b[i - 1])) {
            // Number suffixes (`1.0f32`, `2_u8`) are part of the literal.
            if b[i].is_ascii_digit() {
                i += b[i..].iter().take_while(|&&c| ident(c)).count();
                continue;
            }
            i += 1;
            continue;
        }
        let end = i + b[i..].iter().take_while(|&&c| ident(c)).count();
        let name = &op[i..end];
        // Turbofish arguments name types only, and the `(` after them makes a call of `name`.
        let rest = skip_turbofish(b, end);
        let after = &op[rest..];
        let method = op[..i].ends_with('.') && !op[..i].ends_with("..");
        let path_tail = op[..i].ends_with("::");
        if !path_tail {
            path_start = i;
        }
        if method {
            if after.starts_with('(') {
                let receiver = &op[receiver_start(b, i - 1)..i - 1];
                // An element indexed out of a local (`xs[0].len()`) is a user value when the local holds one.
                let user = indexed_local(receiver).map_or_else(|| user_value(receiver, pos, local), |base| holds_user_value(base, pos, local));
                let inert_read = FIXTURE_READS.contains(&name) && !user;
                let inert_conversion = FIXTURE_CONVERSIONS.contains(&name) && !holds_user_value(receiver, pos, local);
                if !inert_read && !inert_conversion {
                    return None;
                }
            }
        } else if after.starts_with("::") || PLAIN_NAMES.contains(&name) {
        } else if after.starts_with('!') && !after.starts_with("!=") {
            // `format!` can read locals inside its string (`"{got:?}"`), which masking hides.
            if name != "vec" {
                return None;
            }
        } else if after.starts_with('(') {
            let builder = ["Some", "Ok", "Err"].contains(&name)
                || (path_tail && {
                    let path = without_turbofish(&op[path_start..end]);
                    ["Box::new", "String::from", "Vec::new"].iter().any(|p| path.ends_with(p))
                })
                || screaming_or_camel(name);
            if !builder {
                return None;
            }
        } else if after.starts_with(':') || screaming_or_camel(name) {
            // A field name in a struct literal, a constant or a variant.
        } else if path_tail {
            return None;
        } else {
            reads_local = true;
            local(name, pos)?;
        }
        i = rest;
    }
    Some((reads_local, user_value(op, pos, local)))
}

/// The local an element is indexed out of (`xs` of `xs[0]` and `&rows[1][2]`), or `None`.
fn indexed_local(expr: &str) -> Option<&str> {
    let expr = expr.trim_start_matches(['&', '*']);
    let b = expr.as_bytes();
    // Names follow [`inert`]'s rules, so `数` of `数[0]` is a local.
    let n = b.iter().take_while(|&&c| name_byte(c)).count();
    let mut at = n;
    if at == b.len() {
        return None;
    }
    while at < b.len() {
        if b[at] != b'[' {
            return None;
        }
        at = matching(b, at)? + 1;
    }
    local_name(&expr[..n]).then(|| &expr[..n])
}

/// Whether the operator at `at` can call an implementation on a user value. Comparisons, logical
/// operators, borrows and ranges do not count. Operands stop at other operators or separators, so
/// an unrelated user value in the assertion does not make literal arithmetic behavioral.
fn fixture_operator_runs(op: &str, at: usize, pos: usize, local: &LocalAt) -> bool {
    let b = op.as_bytes();
    let c = b[at];
    if !matches!(c, b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' | b'!') {
        return false;
    }
    let previous = at.checked_sub(1).and_then(|i| b.get(i)).copied();
    let next = b.get(at + 1).copied();
    if next == Some(b'=') || (matches!(c, b'&' | b'|') && (next == Some(c) || previous == Some(c))) {
        return false;
    }
    let width = if matches!(c, b'<' | b'>') {
        // `>>` can also close two generic argument lists (`None::<Vec<Amount>>`).
        if next != Some(c) || previous == Some(c) || b.get(at + 2) == Some(&b'=') || (c == b'>' && generic_depth(&b[..at]) > 0) {
            return false;
        }
        2
    } else {
        1
    };
    let binary = previous.is_some_and(|p| is_ident(p) || p >= 0x80 || matches!(p, b')' | b']' | b'}' | b'"' | b'\''));
    if (!binary && !matches!(c, b'-' | b'!')) || (binary && c == b'!') {
        return false;
    }
    if binary && holds_user_value(&op[receiver_start(b, at)..at], pos, local) {
        return true;
    }
    let from = at + width;
    let mut end = from;
    // Prefix borrows and dereferences belong to the right operand, not another binary operator.
    while matches!(b.get(end), Some(b'&' | b'*')) {
        end += 1;
    }
    while end < b.len() {
        match b[end] {
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(b, end) else { return false };
                end = close + 1;
            }
            b'.' if b.get(end + 1) == Some(&b'.') => break,
            b'!' if matches!(b.get(end + 1), Some(b'(' | b'[' | b'{')) => end += 1,
            c if is_ident(c) || c >= 0x80 || matches!(c, b'.' | b':') => end += 1,
            _ => break,
        }
    }
    holds_user_value(&op[from..end], pos, local)
}

/// How many turbofish generic argument lists (`::<…>`, with the `<…>` nested in them) are still
/// open at the end of a whitespace-free operand.
fn generic_depth(op: &[u8]) -> usize {
    let mut depth = 0usize;
    let mut i = 0;
    while i < op.len() {
        if op[i..].starts_with(b"::<") {
            depth += 1;
            i += 3;
            continue;
        }
        match op[i] {
            // A bracketed group inside the arguments, a const block included (`N::<{ 1 << 2 }>`),
            // is skipped whole, as [`angle_end`] skips it; one still open at the end holds the
            // operand.
            b'(' | b'[' | b'{' if depth > 0 => match matching(op, i) {
                Some(close) => i = close,
                None => return depth,
            },
            b'<' if depth > 0 => depth += 1,
            b'>' if depth > 0 && op[i - 1] != b'-' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth
}

/// Where the receiver of the method call whose `.` is at `dot` starts in a whitespace-free operand:
/// back over names, paths, field and method accesses, bracketed groups, macro names and string
/// literals.
fn receiver_start(op: &[u8], dot: usize) -> usize {
    let ident = |c: u8| is_ident(c) || c >= 0x80;
    let mut j = dot;
    while j > 0 {
        let c = op[j - 1];
        if matches!(c, b')' | b']' | b'}') {
            let mut depth = 0usize;
            let mut k = j;
            while k > 0 {
                k -= 1;
                match op[k] {
                    b')' | b']' | b'}' => depth += 1,
                    b'(' | b'[' | b'{' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            j = k;
        } else if ident(c) {
            while j > 0 && ident(op[j - 1]) {
                j -= 1;
            }
        } else if c == b'"' {
            j = op[..j - 1].iter().rposition(|&q| q == b'"').unwrap_or(0);
        } else if (c == b'.' && !(j >= 2 && op[j - 2] == b'.')) || (c == b'!' && j >= 2 && ident(op[j - 2])) {
            j -= 1;
        } else if c == b':' && j >= 2 && op[j - 2] == b':' {
            j -= 2;
        } else {
            break;
        }
    }
    j
}

/// Whether a whitespace-free expression is a value of a [`user_type`]: it starts with such a name
/// (`Input { n: 5 }`, `model::Input(5)`, `Kind::A`), or with a local whose reaching binding is one (`local`).
/// A literal, a macro such as `vec!` and a standard builder such as `Some(…)` are not. A field read
/// (`input.n`, `pair.0`) is the value the struct literal or constructor it reads gives that field,
/// and not a user value when the test does not show it.
fn user_value(expr: &str, pos: usize, local: &LocalAt) -> bool {
    let expr = expr.trim_start_matches(['&', '*']);
    if let Some((base, field)) = last_field(expr) {
        return field_value(base, field, pos, local).is_some_and(|(v, at)| user_value(&v, at, local));
    }
    if expr.starts_with('(') {
        return matching(expr.as_bytes(), 0) == Some(expr.len() - 1) && user_value(&expr[1..expr.len() - 1], pos, local);
    }
    let mut expr = expr;
    loop {
        let n = expr.bytes().take_while(|&c| is_ident(c) || c >= 0x80).count();
        if n == 0 || !expr.as_bytes()[0].is_ascii_lowercase() || !expr[n..].starts_with("::") {
            break;
        }
        expr = &expr[n + 2..];
    }
    let n = expr.bytes().take_while(|&c| is_ident(c) || c >= 0x80).count();
    if n == 0 || expr.as_bytes()[0].is_ascii_digit() {
        return false;
    }
    let (name, after) = expr.split_at(n);
    if user_type(name) {
        return true;
    }
    if after.starts_with(['(', '!', ':']) || screaming_or_camel(name) || PLAIN_NAMES.contains(&name) {
        return false;
    }
    local(name, pos).is_some_and(|(user, _, _)| user)
}

/// Whether a fixture value contains a user value, including nested containers and local aliases.
fn holds_user_value(expr: &str, pos: usize, local: &LocalAt) -> bool {
    let expr = expr.trim_start_matches(['&', '*']);
    if let Some(receiver) = [".as_slice()", ".as_ref()", ".clone()", ".to_vec()", ".to_owned()"].iter().find_map(|suffix| expr.strip_suffix(suffix)) {
        return holds_user_value(receiver, pos, local);
    }
    if let Some((base, field)) = last_field(expr) {
        return field_value(base, field, pos, local).is_some_and(|(v, at)| holds_user_value(&v, at, local));
    }
    // Non-ASCII letters (`数`) are part of a name, as in [`inert`].
    if !expr.is_empty() && !expr.as_bytes()[0].is_ascii_digit() && expr.bytes().all(|c| is_ident(c) || c >= 0x80) {
        return user_value(expr, pos, local) || local(expr, pos).is_some_and(|(_, init, at)| holds_user_value(&init, at, local));
    }
    let b = expr.as_bytes();
    let Some(open) = b.iter().position(|c| matches!(c, b'(' | b'[' | b'{')) else { return user_value(expr, pos, local) };
    let Some(close) = matching(b, open) else { return false };
    // An element indexed out of a local (`xs[0]`, `数[0]`, `rows[1][2]`) is a user value when the
    // local's value holds one.
    if b[open] == b'['
        && let Some(name) = indexed_local(expr)
    {
        return holds_user_value(name, pos, local);
    }
    // Only a whole container exposes its elements, not the result of a method such as `len`.
    if close + 1 != b.len() || expr[..open].bytes().any(|c| !is_ident(c) && !matches!(c, b':' | b'!')) {
        return false;
    }
    if user_value(expr, pos, local) {
        return true;
    }
    split_args(b, open + 1, close).into_iter().any(|(from, to)| {
        let arg = &expr[from..to];
        // A repeated array or vector contains the value before its top-level semicolon.
        let end = top_level_at(arg, ";").first().copied().unwrap_or(arg.len());
        holds_user_value(&arg[..end], pos, local)
    })
}

/// The base and the field of a whitespace-free expression that ends with a field read: `input` and
/// `n` of `input.n`, `pair` and `0` of `pair.0`. Not a range (`0..n`).
fn last_field(expr: &str) -> Option<(&str, &str)> {
    let n = expr.bytes().rev().take_while(|&c| is_ident(c) || c >= 0x80).count();
    let dot = expr.len().checked_sub(n + 1)?;
    (n > 0 && expr.as_bytes()[dot] == b'.' && dot > 0 && expr.as_bytes()[dot - 1] != b'.').then(|| (&expr[..dot], &expr[dot + 1..]))
}

/// The expression a struct literal, tuple constructor or tuple literal gives `field` when `base` (a local, a field
/// read or the literal itself) is one: `5` for `input.n` after `let input = Input { n: 5 };`.
/// Local aliases resolve at their own binding positions. The expression comes with the position
/// where its names are resolved.
fn field_value(base: &str, field: &str, pos: usize, local: &LocalAt) -> Option<(String, usize)> {
    let base = base.trim_start_matches(['&', '*']);
    let (value, at) = if let Some((b, f)) = last_field(base) {
        field_value(b, f, pos, local)?
    } else if plain_local(base) && base.as_bytes()[0].is_ascii_lowercase() {
        let (_, init, at) = local(base, pos)?;
        return field_value(&init, field, at, local);
    } else if base.starts_with('(') && matching(base.as_bytes(), 0) == Some(base.len() - 1) && top_level_at(&base[1..base.len() - 1], ",").is_empty()
    {
        // Without a top-level comma the parentheses only group the value inside them: `(Pair(5))`,
        // and each further layer is unwrapped the same way (`((Pair(5)))`).
        return field_value(&base[1..base.len() - 1], field, pos, local);
    } else {
        (base.to_owned(), pos)
    };
    let v = value.as_bytes();
    let mut open = v.iter().take_while(|&&c| is_ident(c) || c == b':').count();
    // A generic constructor's turbofish (`Pair::<Input>(…)`) comes before its fields.
    if v.get(open) == Some(&b'<') && value[..open].ends_with("::") {
        open = skip_turbofish(v, open - 2);
    }
    // A tuple literal (`(5, Kind::A)`) has no name before its parenthesis.
    let tuple = open == 0 && v.first() == Some(&b'(');
    if (open == 0 && !tuple) || !matches!(v.get(open), Some(b'{' | b'(')) || matching(v, open) != Some(v.len() - 1) {
        return None;
    }
    let args = split_args(v, open + 1, v.len() - 1);
    // Parentheses around one expression without a comma only group it.
    if tuple && args.len() < 2 && !value[..v.len() - 1].trim_end().ends_with(',') {
        return None;
    }
    let text = |&(a, b): &(usize, usize)| value[a..b].to_owned();
    if v[open] == b'(' {
        return args.get(field.parse::<usize>().ok()?).map(|arg| (text(arg), at));
    }
    args.iter()
        .map(text)
        .find_map(|arg| match arg.split_once(':') {
            Some((name, rest)) if name == field && !rest.starts_with(':') => Some(rest.to_owned()),
            None if arg == field => Some(arg),
            _ => None,
        })
        .map(|value| (value, at))
}

/// `s` with every `::<…>` turbofish removed: `Vec::<u8>::new` becomes `Vec::new`.
fn without_turbofish(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let next = if b[i..].starts_with(b"::<") { skip_turbofish(b, i) } else { i };
        if next > i {
            i = next;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The initializer of the last immutable `let <name> = …;` in `body[..before]`: `None` when there is
/// none, `Some(None)` when the reaching binding is `mut`, a pattern or has no initializer. The
/// initializer comes with the offset of its `let`, where the names it reads are resolved.
fn reaching_init(body: &[u8], name: &str, before: usize) -> Option<Option<(String, usize)>> {
    let found = let_init(body, name, before);
    // A `for` pattern binds its names inside the loop body only, to values the loop produces.
    let loop_at = for_binding(body, name, before);
    // A match arm's pattern binds its names inside that arm only, and a closure's parameters
    // inside its body only.
    let inner = loop_at.max(arm_binding(body, name, before)).max(closure_binding(body, name, before));
    match (inner, &found) {
        (Some(l), Some((_, at))) if *at > l => found.map(|(init, _)| init),
        (Some(_), _) => Some(None),
        (None, _) => found.map(|(init, _)| init),
    }
}

/// The function returns the offset of the innermost `for` whose pattern binds `name` at `before`,
/// including the pattern itself.
fn for_binding(body: &[u8], name: &str, before: usize) -> Option<usize> {
    words(body, b"for", 0, before).into_iter().rev().find(|&at| {
        // `in` is found as a word outside the pattern's brackets, so a line break around it still
        // ends the pattern, and the braces of `for Row { n } in …` are not the loop body.
        let Some(kw) = words(body, b"in", at + 3, body.len()).into_iter().find(|&kw| bracket_depth(&body[at + 3..kw]) == 0) else { return false };
        // A block expression as the iterator (`for n in { … } { … }`) comes before the loop body.
        let iter = skip_ws(body, kw + 2);
        let iter = if body.get(iter) == Some(&b'{') { matching(body, iter).map_or(iter, |close| close + 1) } else { iter };
        loop_body(body, iter)
            .is_some_and(|(open, close)| (before < kw || open < before) && before < close && pattern_binds(body, name.as_bytes(), at + 3, kw))
    })
}

/// This function returns the parameter-list offset of the innermost closure that binds `name` at
/// `before`, including parameter declarations. `for_each(|n| assert_eq!(n, 1))` binds `n`.
fn closure_binding(body: &[u8], name: &str, before: usize) -> Option<usize> {
    let mut found = None;
    let mut i = 0;
    while i < before.min(body.len()) {
        if body[i] != b'|' {
            i += 1;
            continue;
        }
        // A closure's `|` follows an opening bracket, a separator, `=` or `move`; `a | b` and
        // `a || b` follow an operand.
        let lead = body[..i].trim_ascii_end();
        let opens = lead.last().is_none_or(|&c| matches!(c, b'(' | b'[' | b'{' | b',' | b'=' | b';')) || lead.ends_with(b"move");
        let Some(close) = body[i + 1..].iter().position(|&c| c == b'|').map(|p| p + i + 1) else { break };
        if !opens || close == i + 1 {
            i = if opens { close + 1 } else { i + 1 };
            continue;
        }
        let from = skip_ws(body, close + 1);
        let end = match body.get(from) {
            Some(b'{') => matching(body, from),
            _ => {
                // The expression body ends at the first `,`, `;` or closing bracket outside its own
                // brackets; a turbofish (`forward::<u8, u16>(body)`) is skipped whole.
                let (mut depth, mut k, mut end) = (0usize, from, None);
                while k < body.len() {
                    let next = skip_turbofish(body, k);
                    if next != k {
                        k = next;
                        continue;
                    }
                    match body[k] {
                        b'(' | b'[' | b'{' => depth += 1,
                        b')' | b']' | b'}' if depth == 0 => {
                            end = Some(k);
                            break;
                        }
                        b')' | b']' | b'}' => depth -= 1,
                        b',' | b';' if depth == 0 => {
                            end = Some(k);
                            break;
                        }
                        _ => {}
                    }
                    k += 1;
                }
                end
            }
        };
        // A parameter's type (`|_: helper|`) binds nothing.
        let binds = split_args(body, i + 1, close).into_iter().any(|(f, t)| pattern_binds(body, name.as_bytes(), f, t));
        if binds && i < before && end.is_some_and(|end| before < end) {
            found = Some(i);
        }
        i = close + 1;
    }
    found
}

/// This function returns the pattern, guard, or `=>` offset of the innermost match arm that binds
/// `name` at `before`. `Some(n) => assert_eq!(n, 1)` binds `n`. `None => …` does not bind `n`.
fn arm_binding(body: &[u8], name: &str, before: usize) -> Option<usize> {
    let mut found = None;
    for arrow in (0..body.len().saturating_sub(1)).filter(|&i| &body[i..i + 2] == b"=>") {
        // The pattern runs back to the `{` or `,` that opens the arm, or to the `}` that ends the
        // block body of the arm before it, which needs no comma.
        let mut depth = 0usize;
        let mut start = arrow;
        while start > 0 {
            match body[start - 1] {
                b'}' if depth == 0
                    && enclosing_open(body, start - 1)
                        .is_some_and(|open| matching(body, open) == Some(start - 1) && body[..open].trim_ascii_end().ends_with(b"=>")) =>
                {
                    break;
                }
                b')' | b']' | b'}' => depth += 1,
                b'(' | b'[' | b'{' if depth == 0 => break,
                b'(' | b'[' | b'{' => depth -= 1,
                b',' if depth == 0 => break,
                _ => {}
            }
            start -= 1;
        }
        // A guard (`Some(x) if x == n`) reads names; it does not bind them.
        let guard = words(body, b"if", start, arrow).first().copied().unwrap_or(arrow);
        if guard >= before {
            if start <= before && pattern_binds(body, name.as_bytes(), start, guard) {
                found = Some(start);
            }
            continue;
        }
        if !pattern_binds(body, name.as_bytes(), start, guard) {
            continue;
        }
        // The arm's body: a block, or an expression up to the `,` or brace that ends the arm.
        let from = skip_ws(body, arrow + 2);
        let end = match body.get(from) {
            Some(b'{') => matching(body, from),
            _ => {
                let mut depth = 0usize;
                (from..body.len()).find(|&i| match body[i] {
                    b'(' | b'[' | b'{' => {
                        depth += 1;
                        false
                    }
                    b')' | b']' | b'}' if depth == 0 => true,
                    b')' | b']' | b'}' => {
                        depth -= 1;
                        false
                    }
                    b',' => depth == 0,
                    _ => false,
                })
            }
        };
        if end.is_some_and(|end| before < end) {
            // The binding starts at the guard, so a `let` inside the guard or the body is later.
            found = Some(guard);
        }
    }
    found
}

/// [`reaching_init`] over `let` bindings alone, with the position of the binding that decides it.
fn let_init(body: &[u8], name: &str, before: usize) -> Option<(Option<(String, usize)>, usize)> {
    let mut found = None;
    for at in words(body, b"let", 0, before) {
        let start = skip_ws(body, at + 3);
        let is_mut = body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace);
        let n0 = if is_mut { skip_ws(body, start + 3) } else { start };
        let n1 = n0 + body[n0..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        let head = body[..at].trim_ascii_end();
        let keyword =
            [&b"if"[..], b"while"].into_iter().find(|k| head.ends_with(k) && !head[..head.len() - k.len()].last().copied().is_some_and(is_ident));
        if keyword.is_some() {
            // `if let` and `while let` bind the pattern's names inside their body only.
            if let Some((eq, open, close)) = let_body(body, n0) {
                let pattern = norm_words(&body[n0..eq]);
                if open < before && before < close && !words(pattern.as_bytes(), name.as_bytes(), 0, pattern.len()).is_empty() {
                    found = Some((None, at));
                }
            }
            continue;
        }
        let stop = statement_end(body, n1);
        if stop > before || block_close(body, at) < before {
            continue;
        }
        let rest = norm_values(&body[n1..stop]);
        let plain = n1 > n0 && (rest.is_empty() || rest.starts_with(':') || rest.starts_with('='));
        if plain && &body[n0..n1] == name.as_bytes() {
            let init = rest.split_once('=').filter(|(ty, _)| ty.is_empty() || ty.starts_with(':')).map(|(_, init)| (init.to_owned(), at));
            found = Some((if is_mut { None } else { init }, at));
        } else if !plain {
            // A pattern that binds the name (`let (a, b) = …`, `let Foo { a, .. } = …`).
            let pattern = norm_words(&body[n0..stop]);
            let pattern = pattern.split_once('=').map_or(pattern.as_str(), |(p, _)| p);
            if !words(pattern.as_bytes(), name.as_bytes(), 0, pattern.len()).is_empty() {
                found = Some((None, at));
            }
        }
    }
    found
}

/// The `=` that ends the pattern of an `if let` or `while let` starting at `from`, and the braces of
/// its body after the scrutinee ([`block_after`]). The `=` sits outside every bracket, so the braces
/// of a struct pattern (`if let Row { n } = …`) are part of the pattern, and it is not part of `==`,
/// `=>`, `..=`, `<=`, `>=` or `!=`.
fn let_body(body: &[u8], from: usize) -> Option<(usize, usize, usize)> {
    let mut depth = 0usize;
    for (i, &c) in body.iter().enumerate().skip(from) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth == 0 => return None,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => return None,
            b'=' if depth == 0
                && !matches!(body.get(i + 1), Some(b'=' | b'>'))
                && !matches!(i.checked_sub(1).map(|j| body[j]), Some(b'=' | b'.' | b'<' | b'>' | b'!')) =>
            {
                return block_after(body, i + 1).map(|(open, close)| (i, open, close));
            }
            _ => {}
        }
    }
    None
}

/// The depth of the brackets left open at the end of `b`.
fn bracket_depth(b: &[u8]) -> isize {
    b.iter()
        .map(|&c| match c {
            b'(' | b'[' | b'{' => 1,
            b')' | b']' | b'}' => -1,
            _ => 0,
        })
        .sum()
}

/// The braces of a `for` loop's body, given where its iterator expression starts. Blocks that belong
/// to that expression (`if … { … } else { … }`, `match … { … }`, `unsafe { … }`) come first.
fn loop_body(body: &[u8], iter: usize) -> Option<(usize, usize)> {
    const OPENERS: [&[u8]; 6] = [b"if", b"else", b"match", b"unsafe", b"async", b"loop"];
    let mut from = iter;
    loop {
        let (open, close) = block_after(body, from)?;
        let part = &body[from..open];
        // Only a keyword outside the expression's own delimiters (not the `if` inside a closure
        // passed to `filter(…)`) opens a block that belongs to the iterator.
        // A raw identifier (`r#loop()`) is a name, not the keyword.
        let opens = OPENERS
            .iter()
            .any(|k| words(part, k, 0, part.len()).into_iter().any(|at| bracket_depth(&part[..at]) == 0 && !part[..at].ends_with(b"r#")));
        if !opens {
            return Some((open, close));
        }
        from = close + 1;
    }
}

/// The braces of the block that follows an expression starting at `from`: the first `{` outside
/// parentheses, brackets, turbofish arguments (`results::<{ 1 + 1 }>()`) and the type of a
/// qualified path (`<Producer as Make<{ 1 + 1 }>>::items()`), and its match.
fn block_after(body: &[u8], from: usize) -> Option<(usize, usize)> {
    let (mut depth, mut i) = (0usize, from);
    while i < body.len() {
        let after = skip_turbofish(body, i);
        if after > i {
            i = after;
            continue;
        }
        let after = qualified_path_end(body, from, i);
        if after > i {
            i = after;
            continue;
        }
        match body[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'{' if depth == 0 => return matching(body, i).map(|close| (i, close)),
            b';' | b'}' if depth == 0 => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn qualified_path_end(body: &[u8], from: usize, at: usize) -> usize {
    if body.get(at) != Some(&b'<') || body[at..].starts_with(b"<=") {
        return at;
    }
    let prev = body[from..at].trim_ascii_end();
    if prev.is_empty() || matches!(prev.last(), Some(b'(' | b'[' | b',' | b'=' | b'!' | b'&' | b'*' | b'|' | b'+' | b'-')) {
        angle_end(body, at)
    } else {
        at
    }
}

/// Where the innermost block holding `at` closes: its `}`, or the end of `body`.
fn block_close(body: &[u8], at: usize) -> usize {
    let mut depth = 0usize;
    for i in (0..at).rev() {
        match body[i] {
            b'}' => depth += 1,
            b'{' if depth == 0 => return matching(body, i).unwrap_or(body.len()),
            b'{' => depth -= 1,
            _ => {}
        }
    }
    body.len()
}

/// `inert` for an operand of the test at `pos`, resolving locals through their initializers.
fn inert_at(body: &[u8], op: &str, pos: usize, depth: usize) -> Option<(bool, bool)> {
    let local = |name: &str, before: usize| -> Option<(bool, String, usize)> {
        if depth > 8 {
            return None;
        }
        let (init, at) = reaching_init(body, name, before)??;
        inert_at(body, &init, at, depth + 1).map(|(_, user)| (user, init, at))
    };
    inert(op, pos, &local)
}

/// `constant-echo` and `fixture-only`: every assertion of the test reads only constants and
/// literals, or the test's own locals bound to them, so no result of the code under test is checked.
fn echoes(v: &View) -> Option<Hit> {
    if v.asserts.is_empty() || v.delegates || v.should_panic {
        return None;
    }
    let body = v.body_without_messages();
    if contains(&body, b"panic!") || contains(&body, b".unwrap_err()") || contains(&body, b".expect_err(") {
        return None;
    }
    let mut reads_local = false;
    for a in &v.asserts {
        let n = guard_arg_count(&a.name);
        if n == 0 {
            return None;
        }
        for &(from, to) in a.args.iter().take(n) {
            let op = norm_values(&body[from - v.t.open..to - v.t.open]);
            reads_local |= inert_at(&body, &op, from - v.t.open, 0)?.0;
        }
    }
    Some(if reads_local {
        v.whole(Rule::FixtureOnly, "every assertion reads only locals the test bound to literals or constants".into())
    } else {
        v.whole(Rule::ConstantEcho, "every assertion compares only constants and literals".into())
    })
}

/// A target CI builds and runs the tests on.
struct Target {
    os: &'static str,
    family: &'static str,
    arch: &'static str,
}

/// The shared gate (Linux) and the FreeBSD workflow run every test.
const CI_TARGETS: &[Target] = &[Target { os: "linux", family: "unix", arch: "x86_64" }, Target { os: "freebsd", family: "unix", arch: "x86_64" }];

/// The printing workflow also runs the app's tests and the UI crate's print tests on Windows.
const WINDOWS_TARGET: Target = Target { os: "windows", family: "windows", arch: "x86_64" };

/// Desktop targets that CI does not test on, by name. A test that builds on one of them tests code
/// or behavior of that platform.
const PLATFORM_TARGETS: &[(&str, Target)] = &[
    ("macOS", Target { os: "macos", family: "unix", arch: "aarch64" }),
    ("macOS", Target { os: "macos", family: "unix", arch: "x86_64" }),
    ("Windows", Target { os: "windows", family: "windows", arch: "x86_64" }),
    ("Windows", Target { os: "windows", family: "windows", arch: "aarch64" }),
];

fn windows_runs(path: &str) -> bool {
    path.starts_with("apps/vectorcraft/") || path == "crates/ui-egui/src/tests/printps.rs"
}

/// The value of the contents of an ordinary Rust string literal: `\x`, `\u{…}` and the single-character
/// escapes decoded. An escape it cannot read is kept as written.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(c @ ('\n' | '\r')) if c == '\n' || chars.peek() == Some(&'\n') => {
                while chars.next_if(|c| matches!(c, ' ' | '\t' | '\n' | '\r')).is_some() {}
            }
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some(c @ ('\\' | '"' | '\'')) => out.push(c),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(v) if v < 0x80 => out.push(char::from(v)),
                    _ => out.push_str(&format!("\\x{hex}")),
                }
            }
            Some('u') if chars.peek() == Some(&'{') => {
                let body: String = chars.by_ref().take_while(|&c| c != '}').collect();
                match u32::from_str_radix(&body[1..].replace('_', ""), 16).ok().and_then(char::from_u32) {
                    Some(v) => out.push(v),
                    None => out.push_str(&format!("\\u{body}}}")),
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The offsets of the commas in an attribute's argument list `s` that separate its arguments:
/// outside brackets and outside string literals, so `target_os = "("` and `path = "a,b.rs"` stay
/// whole.
fn attr_commas(s: &str) -> Vec<usize> {
    let b = s.as_bytes();
    let (mut depth, mut i, mut out) = (0i32, 0, vec![]);
    while i < b.len() {
        match b[i] {
            b'"' => {
                // A raw string (`r#"…"#`) ends at a quote followed by as many `#` as it opened with,
                // and has no escapes.
                let hashes = b[..i].iter().rev().take_while(|&&c| c == b'#').count();
                let raw = b[..i - hashes].last() == Some(&b'r');
                let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', if raw { hashes } else { 0 })).collect();
                i += 1;
                while i < b.len() && !b[i..].starts_with(&close) {
                    i += if !raw && b[i] == b'\\' { 2 } else { 1 };
                }
                i += close.len();
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => out.push(i),
            _ => {}
        }
        i += 1;
    }
    out
}

/// Whether a (whitespace-free) `cfg` predicate holds on `t`: `None` when it depends on something
/// else (a feature, `debug_assertions`, an unknown key).
fn cfg_value(p: &str, t: &Target) -> Option<bool> {
    cfg_expr_value(p, &|atom| target_cfg_value(atom, t))
}

/// Evaluate boolean combinations without guessing the values of unknown atoms.
fn cfg_expr_value(p: &str, atom: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    for (head, all) in [("all(", true), ("any(", false)] {
        if let Some(args) = p.strip_prefix(head).and_then(|a| a.strip_suffix(')')) {
            let mut parts = vec![];
            let mut start = 0;
            for at in attr_commas(args).into_iter().chain([args.len()]) {
                if at > start {
                    parts.push(cfg_expr_value(&args[start..at], atom));
                }
                start = at + 1;
            }
            return if parts.contains(&Some(!all)) {
                Some(!all)
            } else if parts.iter().all(Option::is_some) {
                Some(all)
            } else {
                None
            };
        }
    }
    if let Some(arg) = p.strip_prefix("not(").and_then(|a| a.strip_suffix(')')) {
        let arg = arg.trim();
        let arg = arg.strip_suffix(',').unwrap_or(arg).trim_end();
        return cfg_expr_value(arg, atom).map(|v| !v);
    }
    atom(p)
}

fn target_cfg_value(p: &str, t: &Target) -> Option<bool> {
    // An ordinary or raw string value: `"linux"`, `r"linux"`, `r#"linux"#`.
    // An ordinary string is compared by its decoded value (`"\x6cinux"` is `linux`); a raw string's
    // contents are kept as written.
    let (key, value) = p.split_once('=').map_or((p, String::new()), |(k, v)| match v.strip_prefix('r') {
        Some(raw) => (k, raw_literal_body(raw).unwrap_or(raw).to_owned()),
        None => (k, unescape(v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v))),
    });
    let value = value.as_str();
    match key {
        "test" => Some(true),
        "unix" => Some(t.family == "unix"),
        "windows" => Some(t.family == "windows"),
        "target_os" => Some(t.os == value),
        "target_family" => Some(t.family == value),
        "target_arch" => Some(t.arch == value),
        "target_pointer_width" => Some(value == "64"),
        _ => None,
    }
}

/// A `cfg` attribute found by [`cfg_attrs`].
struct CfgAttr {
    pred: String,
    /// The offset of the attribute's `cfg` or `cfg_attr`.
    at: usize,
    /// The offset of its closing `]`.
    end: usize,
    inner: bool,
}

/// The `#[cfg(…)]`, `#![cfg(…)]` and `#[cfg_attr(<condition>, cfg(…))]` attributes in `m[from..to]`,
/// sorted by offset. A nested `cfg` becomes `any(not(<condition>),<predicate>)`: it removes the item
/// only when the condition holds. `m` is the masked text of `src`.
fn cfg_attrs(m: &[u8], src: &[u8], from: usize, to: usize) -> Vec<CfgAttr> {
    let mut out = vec![];
    for (word, nested) in [(&b"cfg"[..], false), (&b"cfg_attr"[..], true)] {
        for at in words(m, word, from, to) {
            let before = m[..at].trim_ascii_end();
            let Some(hash) = before.strip_suffix(b"[").map(<[u8]>::trim_ascii_end) else { continue };
            let inner = hash.ends_with(b"#!");
            if !inner && !hash.ends_with(b"#") {
                continue;
            }
            let open = skip_ws(m, at + word.len());
            let Some(close) = (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten() else { continue };
            let end = skip_ws(m, close + 1);
            if m.get(end) != Some(&b']') {
                continue;
            }
            let text = pred_text(&src[open + 1..close]);
            if !nested {
                out.push(CfgAttr { pred: text, at, end, inner });
                continue;
            }
            for pred in cfg_attr_preds(&text, None) {
                out.push(CfgAttr { pred, at, end, inner });
            }
        }
    }
    out.sort_by_key(|a| a.at);
    out
}

/// The `cfg` predicates inside the arguments of a `cfg_attr(<condition>, …)`, each made
/// `any(not(<conditions>),<predicate>)`. A nested `cfg_attr` adds its condition to the enclosing
/// ones: `cfg_attr(unix, cfg_attr(test, cfg(p)))` gives `any(not(all(unix,test)),p)`.
fn cfg_attr_preds(text: &str, outer: Option<&str>) -> Vec<String> {
    let cuts = attr_commas(text);
    let Some(&first) = cuts.first() else { return vec![] };
    let cond = match outer {
        Some(o) => format!("all({o},{})", &text[..first]),
        None => text[..first].to_owned(),
    };
    let mut out = vec![];
    let mut start = first + 1;
    for cut in cuts[1..].iter().copied().chain([text.len()]) {
        let arg = text.get(start..cut).unwrap_or("");
        if let Some(p) = arg.strip_prefix("cfg(").and_then(|p| p.strip_suffix(')')) {
            out.push(format!("any(not({cond}),{p})"));
        } else if let Some(n) = arg.strip_prefix("cfg_attr(").and_then(|p| p.strip_suffix(')')) {
            out.extend(cfg_attr_preds(n, Some(&cond)));
        }
        start = cut + 1;
    }
    out
}

/// A `cfg` predicate's source text without whitespace or comments. Masking would also blank the
/// string literals `target_os = "macos"` needs, so only comments are blanked.
fn pred_text(src: &[u8]) -> String {
    norm(&mask_parts(&String::from_utf8_lossy(src), true, false))
}

/// The predicates of the `cfg` attributes of [`cfg_spans`] whose item holds `pos`, each with the
/// offsets where its attribute starts and ends.
fn cfgs_at(spans: &[CfgSpan], pos: usize) -> Vec<(String, usize, usize)> {
    spans.iter().filter(|s| s.span.0 <= pos && pos <= s.span.1).map(|s| (s.pred.clone(), s.at, s.end)).collect()
}

/// A `cfg` attribute and the item it covers, from its start to its closing brace.
struct CfgSpan {
    pred: String,
    at: usize,
    end: usize,
    span: (usize, usize),
}

/// Every `cfg` attribute in `src` ([`cfg_attrs`]) with the item it covers, read once per file and
/// queried for each test or declaration with [`cfgs_at`].
fn cfg_spans(m: &[u8], src: &[u8]) -> Vec<CfgSpan> {
    let mut out = vec![];
    for CfgAttr { pred, at, end, inner } in cfg_attrs(m, src, 0, m.len()) {
        let span = if inner {
            // An inner attribute covers the file (or the module) it opens.
            let enclosing = m[..at].iter().rposition(|&c| c == b'{');
            enclosing.and_then(|o| matching(m, o).map(|c| (o, c))).unwrap_or((0, m.len()))
        } else {
            // Later attributes can hold `;` (`#[test_case(1; "one")]`); skip them whole, as `fn_after` does.
            let mut after = end + 1;
            while m[skip_ws(m, after)..].starts_with(b"#[") {
                let Some(close) = matching(m, skip_ws(m, after) + 1) else { break };
                after = close + 1;
            }
            let Some(stop) = m[after..].iter().position(|&c| c == b'{' || c == b';').map(|p| p + after) else { continue };
            // A function's signature can hold `;` (`-> [u8; 2]`), so its body is found as `fn_after` finds it.
            if let Some(&kw) = words(m, b"use", after, stop).first() {
                (at, statement_end(m, kw))
            } else {
                let open = match words(m, b"fn", after, stop).first() {
                    Some(&kw) => body_open(m, kw + 2),
                    None => (m[stop] == b'{').then_some(stop),
                };
                match open.and_then(|open| matching(m, open)) {
                    Some(close) => (at, close),
                    None => continue,
                }
            }
        };
        out.push(CfgSpan { pred, at, end, span });
    }
    out
}

/// Whether the files directly in `dir` are crate target roots: `tests`, `benches` or `examples`
/// beside a crate's `src`, or `src/bin`.
fn is_root_dir(dir: &str) -> bool {
    let outside_src = |d: &str| dir.strip_suffix(d).is_some_and(|crate_dir| !crate_dir.split('/').any(|s| s == "src"));
    ["/tests", "/benches", "/examples"].iter().any(|d| outside_src(d)) || dir.ends_with("/src/bin")
}

/// Whether the modules the file `path` declares by name sit in its own directory: `mod.rs`,
/// `lib.rs`, `main.rs` and every crate root (`tests/smoke.rs`, `build.rs`).
fn owns_its_dir(path: &str) -> bool {
    let file = path.rsplit_once('/').map_or(path, |(_, f)| f);
    ["mod.rs", "lib.rs", "main.rs"].contains(&file) || module_parent(path).is_none()
}

/// Whether `path` is a `mod.rs` one directory below a target directory (`tests/common/mod.rs`).
fn beside_roots(path: &str) -> bool {
    path.rsplit_once('/').is_some_and(|(dir, file)| file == "mod.rs" && dir.rsplit_once('/').is_some_and(|(up, _)| is_root_dir(up)))
}

/// The routes to each [`beside_roots`] file of `files`: every target root in the directory above it
/// (`tests/smoke.rs` for `tests/common/mod.rs`) may load it with `mod common;`.
fn root_routes(files: &[String]) -> Overrides {
    let mut out: Overrides = HashMap::new();
    for child in files.iter().filter(|p| beside_roots(p)) {
        let Some((up, _)) = child.rsplit_once('/').and_then(|(d, _)| d.rsplit_once('/')) else { continue };
        let roots = files.iter().filter(|p| p.rsplit_once('/').is_some_and(|(d, f)| d == up && f.ends_with(".rs")));
        out.entry(child.clone()).or_default().extend(roots.map(|r| (r.clone(), vec![])));
    }
    out
}

/// `overrides` with the routes of [`root_routes`] added.
fn with_root_routes(mut overrides: Overrides, files: &[String]) -> Overrides {
    for (child, routes) in root_routes(files) {
        let known = overrides.entry(child).or_default();
        for route in routes {
            if !known.contains(&route) {
                known.push(route);
            }
        }
    }
    overrides
}

/// The module name a file declares and the files that may declare it with `mod <name>;`, or `None`
/// for a crate root (`lib.rs`, `main.rs`, `build.rs`, a file directly in `tests`, `benches` or
/// `examples` beside a crate's `src`, or a file directly in `src/bin`). A `tests` directory under
/// `src` holds modules, not test targets. A `mod.rs` one directory below a target directory
/// (`tests/common/mod.rs`) has no candidates here: the target roots beside that directory load it
/// (`tests/smoke.rs` with `mod common;`), and [`root_routes`] lists them.
fn module_parent(path: &str) -> Option<(&str, Vec<String>)> {
    let (dir, file) = path.rsplit_once('/')?;
    if beside_roots(path) {
        return Some((dir.rsplit_once('/')?.1, vec![]));
    }
    if ["lib.rs", "main.rs", "build.rs"].contains(&file) || (is_root_dir(dir) && file != "mod.rs") {
        return None;
    }
    let (name, parent) = if file == "mod.rs" { dir.rsplit_once('/').map(|(p, n)| (n, p))? } else { (file.strip_suffix(".rs")?, dir) };
    let mut candidates: Vec<String> = ["mod.rs", "lib.rs", "main.rs"].iter().map(|f| format!("{parent}/{f}")).collect();
    candidates.push(format!("{parent}.rs"));
    Some((name, candidates))
}

/// Where a module file is loaded from: the file `path`, the name `name` it declares by default and
/// the inline modules `chain` (outermost first) its declaration must sit in.
struct Loaded<'a> {
    path: &'a str,
    name: &'a str,
    chain: &'a [String],
}

/// The `cfg` predicates under which `src`, the file `parent`, loads `want`: those on the
/// `mod <name>;` declarations that load it (by name, or through a `#[path]` override) and on the
/// items, inline modules and file around them, with the 1-based lines of those declarations and
/// attributes. Several declarations that load the file join into one `any(all(…), …)`. `None`
/// when `src` loads no such file. `owns_dir` reads `parent` as loaded through `#[path]`, which
/// declares its modules in its own directory, as a `mod.rs` or a crate root does. `via` keeps only
/// the declarations that load `want` by name (`Named`) or through `#[path]` (`Path`).
fn declared_cfgs(src: &str, parent: &str, want: &Loaded, owns_dir: bool, via: Via) -> Option<(Vec<String>, Vec<usize>)> {
    let m = mask(src);
    let lines = Lines::new(src);
    let (dir, file) = parent.rsplit_once('/').unwrap_or(("", parent));
    let mod_rs = owns_dir || owns_its_dir(parent);
    let mut default_dir = if mod_rs { dir.to_owned() } else { join_path(dir, file.strip_suffix(".rs").unwrap_or(file)) };
    for seg in want.chain {
        default_dir = join_path(&default_dir, seg);
    }
    let (mut each, mut at_lines) = (vec![], vec![]);
    // The file's `cfg` attributes, read on the first declaration that loads `want`.
    let mut spans: Option<Vec<CfgSpan>> = None;
    for at in words(&m, b"mod", 0, m.len()) {
        let start = skip_ws(&m, at + 3);
        let end = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
        if end == start || m.get(skip_ws(&m, end)) != Some(&b';') {
            continue;
        }
        // The conditions under which the inline modules around the declaration resolve to `want.chain`.
        let mut via_chain: Vec<Vec<String>> =
            inline_routes(&m, src.as_bytes(), at).into_iter().filter(|(c, _)| c == want.chain).map(|(_, k)| k).collect();
        let inline_cond = match via_chain.len() {
            0 => continue,
            1 => via_chain.pop().filter(|k| !k.is_empty()).map(|k| format!("all({})", k.join(","))),
            _ => Some(format!("any({})", via_chain.iter().map(|k| format!("all({})", k.join(","))).collect::<Vec<_>>().join(","))),
        };
        let item = m[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        // A `cfg_attr` override loads its path where its condition holds, and the default (or a
        // plain `#[path]`) elsewhere.
        let conditional = cfg_attr_paths(&m, src.as_bytes(), item, at);
        let overrides_here = |rel: &str| override_path(dir, file, mod_rs, want.chain, rel) == want.path;
        let fallback = match path_attr(&m, src.as_bytes(), item, at) {
            Some(rel) => via != Via::Named && overrides_here(&rel),
            None => {
                via != Via::Path
                    && &m[start..end] == want.name.as_bytes()
                    && [format!("{}.rs", want.name), format!("{}/mod.rs", want.name)].iter().any(|rel| join_path(&default_dir, rel) == want.path)
            }
        };
        let selected: Vec<&str> = conditional.iter().filter(|(_, rel)| via != Via::Named && overrides_here(rel)).map(|(c, _)| c.as_str()).collect();
        let route = match (fallback, selected.is_empty(), conditional.is_empty()) {
            (true, _, true) => None,
            (true, true, false) => Some(format!("not(any({}))", conditional.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(","))),
            (true, false, false) => {
                let others: Vec<&str> = conditional.iter().filter(|(_, rel)| !overrides_here(rel)).map(|(c, _)| c.as_str()).collect();
                (!others.is_empty()).then(|| format!("not(any({}))", others.join(",")))
            }
            (false, true, _) => continue,
            (false, false, _) => Some(format!("any({})", selected.join(","))),
        };
        // Inner attributes cover the file, and [`cfgs_at`] reads them.
        let attrs: Vec<CfgAttr> = cfg_attrs(&m, src.as_bytes(), item, at).into_iter().filter(|a| !a.inner).collect();
        at_lines.push(lines.of(at));
        // Every line of a multiline attribute counts: an edit inside its predicate changes it.
        at_lines.extend(attrs.iter().flat_map(|a| lines.of(a.at)..=lines.of(a.end)));
        let mut preds: Vec<String> = attrs.into_iter().map(|a| a.pred).collect();
        if let Some(route) = route {
            preds.push(route);
            at_lines.extend(lines.of(skip_ws(&m, item))..=lines.of(at));
        }
        preds.extend(inline_cond);
        for (p, a, e) in cfgs_at(spans.get_or_insert_with(|| cfg_spans(&m, src.as_bytes())), at) {
            preds.push(p);
            at_lines.extend(lines.of(a)..=lines.of(e));
        }
        each.push(preds);
    }
    let preds = match each.len() {
        0 => return None,
        1 => each.pop().unwrap_or_default(),
        _ => vec![format!("any({})", each.iter().map(|p| format!("all({})", p.join(","))).collect::<Vec<_>>().join(","))],
    };
    Some((preds, at_lines))
}

/// The file a `#[path = "<rel>"]` declaration in the file `dir/file` loads. Outside inline modules
/// `rel` is relative to the file's directory; inside them (`chain`, outermost first), to the inline
/// modules' directory under the file's module.
fn override_path(dir: &str, file: &str, mod_rs: bool, chain: &[String], rel: &str) -> String {
    let mut base = dir.to_owned();
    if !chain.is_empty() && !mod_rs {
        base = join_path(&base, file.strip_suffix(".rs").unwrap_or(file));
    }
    for seg in chain {
        base = join_path(&base, seg);
    }
    join_path(&base, rel)
}

/// The files that `#[path]` declarations in `src`, the file `parent`, load, each with the inline
/// modules its declaration sits in.
fn path_children(src: &str, parent: &str) -> Vec<(String, Vec<String>)> {
    let m = mask(src);
    let (dir, file) = parent.rsplit_once('/').unwrap_or(("", parent));
    let mod_rs = owns_its_dir(parent);
    let mut out = vec![];
    for at in words(&m, b"mod", 0, m.len()) {
        let start = skip_ws(&m, at + 3);
        let end = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
        if end == start || m.get(skip_ws(&m, end)) != Some(&b';') {
            continue;
        }
        let item = m[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        let rels =
            path_attr(&m, src.as_bytes(), item, at).into_iter().chain(cfg_attr_paths(&m, src.as_bytes(), item, at).into_iter().map(|(_, r)| r));
        let chains: Vec<Vec<String>> = inline_routes(&m, src.as_bytes(), at).into_iter().map(|(chain, _)| chain).collect();
        for rel in rels {
            for chain in &chains {
                out.push((override_path(dir, file, mod_rs, chain, &rel), chain.clone()));
            }
        }
    }
    out
}

/// The files that load a module file through `#[path]`, keyed by the file they load: a sibling such
/// as `graphics.rs` loading `tests_graphics.rs` is not among the files [`module_parent`] names.
type Overrides = HashMap<String, Vec<(String, Vec<String>)>>;

/// Find the files carrying `#[path]` in the work tree or at `base`, then read that tree's sources.
fn discover_path_overrides(root: &Path, base: Option<&str>, read: &dyn Fn(&str) -> Option<String>) -> Overrides {
    let with_path = match base {
        // `-z` lists each path verbatim, NUL-terminated: without it Git quotes a non-ASCII path.
        Some(base) => git(root, &["grep", "-z", "-l", "-w", "path", base, "--", "*.rs"]),
        None => git(root, &["grep", "-z", "--untracked", "-l", "-w", "path", "--", "*.rs"]),
    }
    .unwrap_or_default();
    listed_path_overrides(&with_path, base, read)
}

/// Read paths from `git grep -z -l` (NUL-separated), removing the revision prefix for a base-tree listing.
fn listed_path_overrides(list: &str, base: Option<&str>, read: &dyn Fn(&str) -> Option<String>) -> Overrides {
    let prefix = base.map(|b| format!("{b}:"));
    let sources: Vec<(String, String)> = list
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter_map(|p| match &prefix {
            Some(prefix) => p.strip_prefix(prefix),
            None => Some(p),
        })
        .filter(|p| is_scanned(p))
        .filter_map(|p| read(p).map(|s| (p.to_owned(), s)))
        .collect();
    path_overrides(sources.iter().map(|(p, s)| (p.as_str(), s.as_str())))
}

/// [`Overrides`] for the files `sources`, as `(path, source)` pairs.
fn path_overrides<'a>(sources: impl IntoIterator<Item = (&'a str, &'a str)>) -> Overrides {
    let mut out: Overrides = HashMap::new();
    for (parent, src) in sources {
        if !src.contains("path") {
            continue;
        }
        for (child, chain) in path_children(src, parent) {
            // One entry per parent and inline modules: [`declared_cfgs`] joins the declarations of
            // one file in one module.
            let routes = out.entry(child).or_default();
            if !routes.iter().any(|(p, c)| p == parent && *c == chain) {
                routes.push((parent.to_owned(), chain));
            }
        }
    }
    out
}

/// The string value of a `#[path = "…"]` attribute in `m[from..to]`, written as an ordinary or a
/// raw string literal (`#[path = r"shared.rs"]`, `#[path = r#"shared.rs"#]`). The escapes of an
/// ordinary literal are decoded (`"\x63hild.rs"` names `child.rs`); a raw literal is read as written.
fn path_attr(m: &[u8], src: &[u8], from: usize, to: usize) -> Option<String> {
    words(m, b"path", from, to).into_iter().find_map(|at| {
        let attr = m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|b| b.trim_ascii_end().ends_with(b"#"));
        let eq = skip_ws(m, at + 4);
        let mut q = skip_ws(m, eq + 1);
        if !attr || m.get(eq) != Some(&b'=') {
            return None;
        }
        let raw = m.get(q) == Some(&b'r');
        let hashes = if raw {
            let h = m[q + 1..].iter().take_while(|&&c| c == b'#').count();
            q += 1 + h;
            h
        } else {
            0
        };
        if m.get(q) != Some(&b'"') {
            return None;
        }
        let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
        let end = find(m, &close, q + 1)?;
        let body = String::from_utf8_lossy(&src[q + 1..end]);
        Some(if raw { body.into_owned() } else { unescape(&body) })
    })
}

/// The value of a whitespace-free `path=<literal>` argument, for an ordinary or a raw string literal.
/// The escapes of an ordinary literal are decoded, as in [`path_attr`].
fn path_arg(arg: &str) -> Option<String> {
    let lit = arg.strip_prefix("path=")?;
    let body = whole_literal(lit).map(|l| &l[1..l.len() - 1])?;
    Some(if lit.starts_with('"') { unescape(body) } else { body.to_owned() })
}

/// The `#[cfg_attr(<condition>, path = "…")]` overrides in `m[from..to]`, each as its condition and
/// path. A nested `cfg_attr` adds its condition to the enclosing ones:
/// `cfg_attr(test, cfg_attr(unix, path = "p.rs"))` gives `all(test,unix)`.
fn cfg_attr_paths(m: &[u8], src: &[u8], from: usize, to: usize) -> Vec<(String, String)> {
    let mut out = vec![];
    for at in words(m, b"cfg_attr", from, to) {
        if !m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|b| b.trim_ascii_end().ends_with(b"#")) {
            continue;
        }
        let open = skip_ws(m, at + "cfg_attr".len());
        let Some(close) = (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten() else { continue };
        let text = norm_outside_literals(&mask_parts(&String::from_utf8_lossy(&src[open + 1..close]), true, false));
        out.extend(cfg_attr_path_args(&text, None));
    }
    out
}

/// The `path = "…"` arguments of the whitespace-free arguments `text` of a `cfg_attr(…)`, each with
/// its condition joined to the enclosing ones (`outer`).
fn cfg_attr_path_args(text: &str, outer: Option<&str>) -> Vec<(String, String)> {
    let cuts = attr_commas(text);
    let Some(&first) = cuts.first() else { return vec![] };
    let cond = match outer {
        Some(o) => format!("all({o},{})", &text[..first]),
        None => text[..first].to_owned(),
    };
    let mut out = vec![];
    let mut start = first + 1;
    for cut in cuts[1..].iter().copied().chain([text.len()]) {
        let arg = text.get(start..cut).unwrap_or("");
        if let Some(rel) = path_arg(arg) {
            out.push((cond.clone(), rel));
        } else if let Some(n) = arg.strip_prefix("cfg_attr(").and_then(|p| p.strip_suffix(')')) {
            out.extend(cfg_attr_path_args(n, Some(&cond)));
        }
        start = cut + 1;
    }
    out
}

/// `rel` joined to the directory `base`, with `.` and `..` resolved.
fn join_path(base: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The directory segments of the inline `mod <name> { … }` blocks around `at` in the masked text
/// `m` (`src` unmasked), outermost first. A `mod x;` inside them loads a file under their directory
/// instead of a sibling file. A block's directory is its name, or the value of a `#[path]` on it
/// (`#[path = "platform_impl"] mod platform { mod child; }` loads `platform_impl/child.rs`). A
/// `#[cfg_attr(<condition>, path = "…")]` on a block gives one route per directory: its path where
/// the condition holds, and the default elsewhere. Each route comes with the conditions it needs;
/// at most [`MAX_INLINE_ROUTES`] are kept.
fn inline_routes(m: &[u8], src: &[u8], at: usize) -> Vec<(Vec<String>, Vec<String>)> {
    let mut routes: Vec<(String, Vec<String>)> = vec![(String::new(), vec![])];
    for open in (0..at).filter(|&open| m[open] == b'{' && matching(m, open).is_some_and(|close| close > at)) {
        let head = m[..open].trim_ascii_end();
        let name = head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let before = head[..head.len() - name].trim_ascii_end();
        if name == 0 || !before.ends_with(b"mod") || before[..before.len() - 3].last().copied().is_some_and(is_ident) {
            continue;
        }
        let kw = before.len() - 3;
        let item = m[..kw].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
        let seg = path_attr(m, src, item, kw).unwrap_or_else(|| String::from_utf8_lossy(&head[head.len() - name..]).into_owned());
        let conditional = cfg_attr_paths(m, src, item, kw);
        let mut options: Vec<(String, Vec<String>)> = conditional.iter().map(|(c, rel)| (rel.clone(), vec![c.clone()])).collect();
        let fallback =
            (!conditional.is_empty()).then(|| format!("not(any({}))", conditional.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(",")));
        options.push((seg, fallback.into_iter().collect()));
        routes = routes
            .iter()
            .flat_map(|(dir, conds)| options.iter().map(move |(seg, c)| (join_path(dir, seg), conds.iter().chain(c).cloned().collect())))
            .take(MAX_INLINE_ROUTES)
            .collect();
    }
    routes.into_iter().map(|(dir, conds)| (dir.split('/').filter(|s| !s.is_empty()).map(str::to_owned).collect(), conds)).collect()
}

/// The most routes [`inline_routes`] follows through nested conditional directories.
const MAX_INLINE_ROUTES: usize = 16;

/// For each of `paths`, the `cfg` predicates on the `mod` declarations of its module and the
/// modules above it, read through `read`.
fn module_cfgs(paths: &[String], read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) -> HashMap<String, Vec<String>> {
    module_gates(paths, read, overrides).into_iter().map(|(p, g)| (p, g.preds)).collect()
}

/// The `cfg` predicates a module file inherits ([`module_cfgs`]) and, for each file that declares
/// them, the lines of those declarations and attributes.
#[derive(Default)]
struct Gates {
    preds: Vec<String>,
    sources: Vec<(String, Vec<usize>)>,
    /// Whether a crate target loads the file through at least one route.
    reached: bool,
}

/// [`Gates`] for each of `paths` that inherits a predicate. A file is looked up in the files that
/// may declare its module and in the files above them through inline modules
/// (`mod platform { mod child; }` loads `platform/child.rs`), and in the files of `overrides` that
/// load it through `#[path]`.
fn module_gates(paths: &[String], read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) -> HashMap<String, Gates> {
    let read = cached_read(read);
    paths
        .iter()
        .filter_map(|path| {
            let gates = module_gate(path, &read, overrides, 0, Via::Any);
            (!gates.preds.is_empty()).then(|| (path.clone(), gates))
        })
        .collect()
}

/// The files of `paths` that a crate target loaded through a parent at the base (read through
/// `read_base`) and that no crate target loads now, each with the base files of its routes: a change
/// that removes the last `mod` or `#[path]` declaration on the way to a file compiles its tests out.
fn lost_routes(
    paths: &[String],
    read: &dyn Fn(&str) -> Option<String>,
    overrides: &Overrides,
    read_base: &dyn Fn(&str) -> Option<String>,
    base_overrides: &Overrides,
) -> HashMap<String, Vec<String>> {
    paths
        .iter()
        .filter_map(|path| {
            let base = module_gate(path, read_base, base_overrides, 0, Via::Any);
            // A head with no route at all is lost too: when no file that could load it is left, the
            // parent is unknown and [`module_gate`] counts it as reached, but the base had one.
            if !base.reached || base.sources.is_empty() || !module_gate(path, read, overrides, 0, Via::Any).sources.is_empty() {
                return None;
            }
            Some((path.clone(), base.sources.into_iter().map(|(p, _)| p).collect()))
        })
        .collect()
}

/// Which routes to a file [`module_gate`] follows: a file that is not a `mod.rs` or a crate root
/// declares its modules in a directory named after it when a `mod <name>;` loads it (`Named`), and
/// in its own directory when a `#[path]` loads it (`Path`).
#[derive(Clone, Copy, PartialEq)]
enum Via {
    Any,
    Named,
    Path,
}

/// Resolve each route's ancestors before joining routes, with a bound for cyclic module paths.
fn module_gate(at: &str, read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides, depth: usize, via: Via) -> Gates {
    let mut gates = Gates::default();
    if depth >= 16 {
        return gates;
    }
    let by_path = if via == Via::Named { &[][..] } else { overrides.get(at).map_or(&[][..], Vec::as_slice) };
    // A crate root runs independently of any module declarations that also load it.
    let Some((name, mut candidates)) = module_parent(at) else {
        gates.reached = true;
        return gates;
    };
    let name = name.to_owned();
    let file = at.rsplit_once('/').map_or(at, |(_, f)| f);
    let Some(mut module_dir) = (if file == "mod.rs" {
        at.rsplit_once('/').and_then(|(d, _)| d.rsplit_once('/')).map(|(p, _)| p.to_owned())
    } else {
        at.rsplit_once('/').map(|(d, _)| d.to_owned())
    }) else {
        gates.reached = true;
        return gates;
    };
    let mut chain: Vec<String> = vec![];
    // Each file that loads the module, what it declares, and the routes to it that load the module
    // from there.
    let mut found = vec![];
    // Whether a file that could declare the module exists: when none does, the module's parent is
    // unknown and the file counts as reached.
    let mut parent_read = false;
    // A parent that is neither a `mod.rs` nor a crate root loads the module only through its
    // `mod <name>;` routes.
    let named = |c: &str| if owns_its_dir(c) { Via::Any } else { Via::Named };
    for _ in 0..4 {
        let want = Loaded { path: at, name: &name, chain: &chain };
        // Every file that loads the module is another way in (a library and a binary root
        // can both load it): its tests are off only when every one of them leaves them out.
        if via != Via::Path {
            found.extend(candidates.iter().filter_map(|c| {
                read(c).inspect(|_| parent_read = true).and_then(|s| declared_cfgs(&s, c, &want, false, via)).map(|f| (c.clone(), f, named(c)))
            }));
        }
        if chain.is_empty() {
            for (c, inline) in by_path {
                // A candidate was read with no inline modules; another route through the
                // same file still counts.
                if via != Via::Path && inline.is_empty() && candidates.contains(c) {
                    continue;
                }
                let want = Loaded { path: at, name: &name, chain: inline };
                found.extend(read(c).and_then(|s| declared_cfgs(&s, c, &want, false, via)).map(|f| (c.clone(), f, Via::Any)));
            }
            // A file loaded through `#[path]` owns its directory like a `mod.rs`: its `mod child;`
            // loads the `child.rs` beside it (`impl/platform.rs` loads `impl/child.rs`).
            let path_loaded = overrides
                .keys()
                .filter(|k| via != Via::Path && k.as_str() != at && !owns_its_dir(k) && k.rsplit_once('/').is_some_and(|(d, _)| d == module_dir));
            for owner in path_loaded {
                found.extend(read(owner).and_then(|s| declared_cfgs(&s, owner, &want, true, via)).map(|f| (owner.clone(), f, Via::Path)));
            }
        }
        if via == Via::Path || beside_roots(at) {
            break;
        }
        let Some((up, seg)) = module_dir.rsplit_once('/').map(|(u, s)| (u.to_owned(), s.to_owned())) else { break };
        let Some((_, next)) = module_parent(&format!("{module_dir}.rs")) else { break };
        chain.insert(0, seg);
        candidates = next;
        module_dir = up;
    }
    let mut each = vec![];
    // Through `#[path]` alone, a file no `#[path]` declaration loads is not reached.
    gates.reached = found.is_empty() && !parent_read && via != Via::Path;
    for (parent, (mut preds, lines), parent_via) in found {
        let ancestors = module_gate(&parent, read, overrides, depth + 1, parent_via);
        // A parent that no crate target loads (a file left on disk after its `mod` line was
        // removed) is not a route, so it cannot stand in for an ungated one.
        if !ancestors.reached {
            continue;
        }
        gates.reached = true;
        preds.extend(ancestors.preds);
        gates.sources.push((parent, lines));
        gates.sources.extend(ancestors.sources);
        each.push(preds);
    }
    gates.preds = match each.len() {
        0 => vec![],
        1 => each.pop().unwrap_or_default(),
        _ => vec![format!("any({})", each.iter().map(|p| format!("all({})", p.join(","))).collect::<Vec<_>>().join(","))],
    };
    gates
}

/// A test that a `cfg` compiles out on every target CI runs tests on.
fn never_run(v: &View, ctx: &Ctx) -> Option<Hit> {
    let local = cfgs_at(&v.file.cfgs, v.t.fn_at);
    // A change to an attribute that turns the test off counts as a change to the test, on any line
    // of a multiline attribute.
    // An attribute whose predicate holds on every target CI tests on (`unix` without Windows) does
    // not turn the test off, so its lines do not count.
    let windows = windows_runs(v.file.path).then_some(&WINDOWS_TARGET);
    let excludes = |p: &str| !CI_TARGETS.iter().chain(windows).all(|t| cfg_value(p, t) == Some(true));
    let attr_lines: Vec<usize> =
        local.iter().filter(|(p, _, _)| excludes(p)).flat_map(|&(_, at, end)| v.file.lines.of(at)..=v.file.lines.of(end)).collect();
    let mut preds: Vec<String> = local.into_iter().map(|(p, _, _)| p).collect();
    preds.extend(ctx.module_cfgs.get(v.file.path).into_iter().flatten().cloned());
    if preds.is_empty() {
        return None;
    }
    let off = |t: &Target| preds.iter().any(|p| cfg_value(p, t) == Some(false));
    if CI_TARGETS.iter().chain(windows).all(off) {
        let shown: Vec<String> = preds.iter().filter(|p| p.as_str() != "test").map(|p| format!("cfg({p})")).collect();
        let mut note = format!("{} leaves it out of every target CI tests on", shown.join(", "));
        let mut builds: Vec<&str> = PLATFORM_TARGETS.iter().filter(|(_, t)| !off(t)).map(|(name, _)| *name).collect();
        builds.dedup();
        if !builds.is_empty() {
            note += &format!("; it builds on {}, so run it there", builds.join(" and "));
        }
        let mut hit = v.whole(Rule::NeverRun, note);
        hit.report_only = !builds.is_empty();
        // Enclosing attributes count as separate lines, so an edit to code between them and the
        // test does not count.
        hit.gates = attr_lines.into_iter().filter(|&l| l < hit.first).collect();
        return Some(hit);
    }
    None
}

/// What may follow a screen rect in an exact-pixel comparison: a corner, an edge or a size.
const RECT_PARTS: &[&str] = &[
    ".min",
    ".max",
    ".left_top()",
    ".right_bottom()",
    ".center()",
    ".size()",
    ".width()",
    ".height()",
    ".left()",
    ".right()",
    ".top()",
    ".bottom()",
];

/// Whether a whitespace-free operand reads a screen rect: an identifier `rect`, or one that starts
/// with `rect_` or ends with `_rect` (a call to one included), taken whole or through
/// [`RECT_PARTS`]. Document geometry (artboards, `x0`/`y0` corners, a document's nodes) and a rect
/// passed on as an argument do not count.
fn names_rect(op: &str) -> bool {
    if ["artboard", ".x0", ".y0", ".x1", ".y1", "obox"].iter().any(|w| op.contains(w)) {
        return false;
    }
    let document = |w: &str| w == "doc" || w == "document" || w.starts_with("doc_") || w.ends_with("_doc");
    if op.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(document) {
        return false;
    }
    let b = op.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !is_ident(b[i]) || (i > 0 && is_ident(b[i - 1])) {
            i += 1;
            continue;
        }
        let end = i + b[i..].iter().take_while(|&&c| is_ident(c)).count();
        let w = &op[i..end];
        if w == "rect" || w.starts_with("rect_") || w.ends_with("_rect") {
            let mut after = end;
            if b.get(after) == Some(&b'(') {
                after = matching(b, after).map_or(b.len(), |c| c + 1);
            }
            // The rect and its parts make up the whole operand: `a.width() - b.width()` compares two
            // rects, not one with a number.
            let mut rest = &op[after..];
            while let Some(r) = RECT_PARTS.iter().chain(&[".x", ".y"]).find_map(|p| rest.strip_prefix(p)) {
                rest = r;
            }
            // Only grouping parentheses may surround it: in `count_items(button_rect)` the rect is a
            // call's argument, and the operand is what the call returns.
            let lead = op[..i].trim_start_matches(['&', '*']);
            let lb = lead.as_bytes();
            let call = (1..lb.len()).any(|k| lb[k] == b'(' && (is_ident(lb[k - 1]) || matches!(lb[k - 1], b'!' | b'>')));
            let groups = lead.matches('(').count();
            let path = lead.trim_start_matches(['&', '*', '(']);
            if !call && rest.len() == groups && rest.bytes().all(|c| c == b')') && !path.contains(['+', '-', '*', '/', '%', ',', '(']) {
                return true;
            }
        }
        i = end;
    }
    false
}

/// Whether a whitespace-free operand is only numbers, alone or in `pos2`, `vec2` or `Rect` builders.
fn only_numbers(op: &str) -> bool {
    let mut rest = op.trim_start_matches('&').replace("egui::", "").replace("emath::", "");
    for builder in ["Rect::from_min_max", "Rect::from_min_size", "Rect::from_center_size", "Pos2::new", "Vec2::new", "pos2", "vec2", "Some"] {
        rest = rest.replace(builder, "");
    }
    let rest = rest.replace("f32", "");
    rest.bytes().any(|c| c.is_ascii_digit()) && rest.bytes().all(|c| c.is_ascii_digit() || b".,()-+_".contains(&c))
}

/// An assertion in a UI test that a rect, or a coordinate or size of one, equals numbers written out.
fn exact_pixels(v: &View) -> Vec<Hit> {
    if !contains(&v.file.m, b"egui") {
        return vec![];
    }
    v.asserts
        .iter()
        .filter_map(|a| {
            let arg = |i: usize| a.args.get(i).map(|&(f, t)| norm(&v.file.m[f..t]));
            let ((l, r), last) = if a.name.ends_with("_eq") {
                ((arg(0)?, arg(1)?), *a.args.get(1)?)
            } else if PLAIN_ASSERTS.contains(&a.name.as_str()) {
                let cond = arg(0)?;
                let at = *top_level_at(&cond, "==").first()?;
                ((cond[..at].to_owned(), cond[at + 2..].to_owned()), *a.args.first()?)
            } else {
                return None;
            };
            let pixel = (names_rect(&l) && only_numbers(&r)) || (names_rect(&r) && only_numbers(&l));
            pixel.then(|| v.hit_through(a.at, last, Rule::ExactPixel, format!("{}! compares a rect with numbers written out", a.name)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx { ci_env: ["SET_IN_CI".to_owned()].into_iter().collect(), ..Ctx::default() }
    }

    /// The rule ids of `src`'s hits, as `(line, rule)`.
    fn hits(src: &str) -> Vec<(usize, &'static str)> {
        hits_in("crates/x/src/tests.rs", src, &ctx())
    }

    fn hits_in(path: &str, src: &str, ctx: &Ctx) -> Vec<(usize, &'static str)> {
        lint_file(path, src, ctx).into_iter().map(|h| (h.line, h.rule.id())).collect()
    }

    /// A new directory under the system temporary directory, created for this guard alone and
    /// removed when the guard is dropped, including when an assertion fails.
    struct TempRepo(tempfile::TempDir);

    impl TempRepo {
        fn new(name: &str) -> Self {
            Self(tempfile::Builder::new().prefix(&format!("test-lint-{name}-")).tempdir().unwrap())
        }
    }

    impl std::ops::Deref for TempRepo {
        type Target = Path;

        fn deref(&self) -> &Path {
            self.0.path()
        }
    }

    #[test]
    fn a_direct_length_guard_counts_the_items_each_view_needs() {
        let good = "#[test]\nfn t() {\n    let xs = f();\n    assert_eq!(xs.len(), 3);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        let chunked = good.replace("xs.iter().all(|x| *x > 0)", "xs.as_chunks::<2>().0.iter().all(|[a, b]| a == b)");
        let short_chunks = chunked.replace("assert_eq!(xs.len(), 3);", "assert_eq!(xs.len(), 1);");
        assert_eq!(hits(&short_chunks), [(5, "all-unguarded")], "one item makes no chunk of two");
        for view in ["xs.windows(2).all(|w| w[0] < w[1])", "xs.chunks_exact(2).all(|c| c[0] < c[1])"] {
            let short = good.replace("assert_eq!(xs.len(), 3);", "assert_eq!(xs.len(), 1);").replace("xs.iter().all(|x| *x > 0)", view);
            assert_eq!(hits(&short), [(5, "all-unguarded")], "{view} after a length of one");
            let long = short.replace("assert_eq!(xs.len(), 1);", "assert!(xs.len() >= 2);");
            assert_eq!(hits(&long), [], "{view} after a length of at least two");
            let joined = format!("#[test]\nfn t() {{\n    let xs = f();\n    assert!(xs.len() >= 2 && {view});\n}}\n");
            assert_eq!(hits(&joined), [], "{view} in the same condition as a length of at least two");
            let reversed = joined.replace("xs.len() >= 2", "2 <= xs.len()");
            assert_eq!(hits(&reversed), [], "{view} after a reversed comparison");
            let strict = short.replace("assert_eq!(xs.len(), 1);", "assert!(xs.len() > 1);");
            assert_eq!(hits(&strict), [], "{view} after a length of more than one");
            let strict_reversed = short.replace("assert_eq!(xs.len(), 1);", "assert!(1 < xs.len());");
            assert_eq!(hits(&strict_reversed), [], "{view} after a reversed strict comparison");
            let strict_short = short.replace("assert_eq!(xs.len(), 1);", "assert!(xs.len() > 0);");
            assert_eq!(hits(&strict_short), [(5, "all-unguarded")], "{view} after a length of more than zero");
            let unbounded = joined.replace("xs.len() >= 2", "xs.len() > 0xffff_ffff_ffff_ffffusize");
            assert_eq!(hits(&unbounded), [(4, "all-unguarded")], "{view} after a strict bound past the largest length");
        }
        let counted = good.replace("assert_eq!(xs.len(), 3);", "assert_eq!(xs.iter().count(), 3);");
        assert_eq!(hits(&counted), [], "a count of the local's iterator");
        let counted_cleared = counted.replace("    assert!(xs", "    xs.clear();\n    assert!(xs");
        assert_eq!(hits(&counted_cleared), [(6, "all-unguarded")], "a count of the local's iterator before a clear");
    }

    #[test]
    fn all_needs_a_non_empty_guard() {
        let bad = "#[test]\nfn t() {\n    let xs = f();\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(bad), [(4, "all-unguarded")]);
        let good = "#[test]\nfn t() {\n    let xs = f();\n    assert_eq!(xs.len(), 3);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(good), []);
        let cleared = good.replace("    assert!(xs", "    xs.clear();\n    assert!(xs");
        assert_eq!(hits(&cleared), [(6, "all-unguarded")], "a length check of a collection cleared after it");
        let field = good.replace("    assert!(xs", "    other.xs.clear();\n    assert!(xs");
        assert_eq!(hits(&field), [], "a field cleared after checking the local's length");
        let path = good.replace("    assert!(xs", "    other:: xs.clear();\n    assert!(xs");
        assert_eq!(hits(&path), [], "a path cleared after checking the local's length");
        let saved = good.replace("assert_eq!(xs.len(), 3);", "let n = xs.len(); assert_eq!(n, 3); other.xs.clear();");
        assert_eq!(hits(&saved), [], "a field cleared after checking the local's saved length");
        let count = good.replace("assert_eq!(xs.len(), 3);", "let n = xs.len(); assert_eq!(n, 3);");
        assert_eq!(hits(&count), [], "an assertion on the saved length");
        let range = count.replace("assert_eq!(n, 3)", "assert_eq!(0..n, 0..3)");
        assert_eq!(hits(&range), [], "a range equality reads the saved length");
        let inclusive = range.replace("0..", "0..=");
        assert_eq!(hits(&inclusive), [], "an inclusive range equality reads the saved length");
        let drained = good.replace("    assert!(xs", "    let _ = 0..xs.drain(..).count();\n    assert!(xs");
        assert_eq!(hits(&drained), [(6, "all-unguarded")], "a range operand drains the collection after its length check");
        let count_field = count.replace("assert_eq!(n, 3)", "assert_eq!(other.n, 3)");
        assert_eq!(hits(&count_field), [(5, "all-unguarded")], "a field is not the saved length");
        let spaced_count_field = count_field.replace("other.n", "other. n");
        assert_eq!(hits(&spaced_count_field), [(5, "all-unguarded")], "whitespace before the field name");
        let count_path = count.replace("assert_eq!(n, 3)", "assert_eq!(other::n, 3)");
        assert_eq!(hits(&count_path), [(5, "all-unguarded")], "a path is not the saved length");
        let spaced_count_path = count_path.replace("other::n", "other:: n");
        assert_eq!(hits(&spaced_count_path), [(5, "all-unguarded")], "whitespace before the path segment");
        let replaced = good.replace("    assert!(xs", "    xs = g();\n    assert!(xs");
        assert_eq!(hits(&replaced), [(6, "all-unguarded")], "a length check of a collection replaced after it");
        let sorted = good.replace("    assert!(xs", "    xs.sort();\n    assert!(xs");
        assert_eq!(hits(&sorted), [], "a call that keeps every item");
        let cleaned = good.replace("> 0));\n", "> 0));\n    xs.clear();\n");
        assert_eq!(hits(&cleaned), [], "a collection cleared after the assertion it guards");
        let between = good.replace("> 0));\n", "> 0));\n    xs.clear();\n    assert!(xs.iter().all(|x| *x > 1));\n");
        assert_eq!(hits(&between), [(7, "all-unguarded")], "only the assertion after the clear");
    }

    #[test]
    fn a_later_or_inner_length_check_guards_all_while_the_collection_holds() {
        let good = "#[test]\nfn t() {\n    let xs = f();\n    assert_eq!(xs.len(), 3);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        let later = "#[test]\nfn t() {\n    let mut xs = f();\n    assert!(xs.iter().all(|x| *x > 0));\n    assert_eq!(xs.len(), 3);\n}\n";
        assert_eq!(hits(later), [], "a later length check with nothing between");
        let later_pushed = later.replace("    assert_eq!(xs.len()", "    xs.push(1);\n    assert_eq!(xs.len()");
        assert_eq!(hits(&later_pushed), [(4, "all-unguarded")], "a later length check after a push");
        let later_replaced = later.replace("    assert_eq!(xs.len()", "    xs = g();\n    assert_eq!(xs.len()");
        assert_eq!(hits(&later_replaced), [(4, "all-unguarded")], "a later length check after a replacement");
        let inside = good.replace("assert_eq!(xs.len(), 3);", "assert_eq!({ let n = xs.len(); xs.clear(); n }, 3);");
        assert_eq!(hits(&inside), [(5, "all-unguarded")], "an operand that clears the collection after reading its length");
        let field_inside = good.replace("assert_eq!(xs.len(), 3);", "assert_eq!({ let n = xs.len(); other.xs.clear(); n }, 3);");
        assert_eq!(hits(&field_inside), [], "an operand that clears a field after reading the local's length");
        let spaced_field = field_inside.replace("other.xs", "other. xs");
        assert_eq!(hits(&spaced_field), [], "whitespace before the field name");
        let refreshed = good.replace("assert_eq!(xs.len(), 3);", "assert_eq!({ xs = g(); xs.len() }, 3);");
        assert_eq!(hits(&refreshed), [], "an operand that replaces the collection before reading its length");
        let chunked = good.replace("xs.iter().all(|x| *x > 0)", "xs.as_chunks::<2>().0.iter().all(|[a, b]| a == b)");
        assert_eq!(hits(&chunked), [], "a turbofish view in the assertion itself");
        let inner = "#[test]\nfn t() {\n    assert!(rows().iter().all(|r| r.len() == 3));\n}\n";
        assert_eq!(hits(inner), [(3, "all-unguarded")], "a length inside the predicate is about each item");
        let none = "#[test]\nfn t() {\n    assert!(warnings().iter().all(|w| !w.contains(\"lost\")), \"no warning\");\n}\n";
        assert_eq!(hits(none), [], "all(|w| !…) says that no item matches");
        let other = "#[test]\nfn t() {\n    assert!(listed().iter().all(|e| e[\"id\"] != id));\n    assert!([0, 4, 20].iter().all(|&i| glow[i].a() == 0));\n}\n";
        assert_eq!(hits(other), [], "one != comparison, and an array literal");
        let indexed = "#[test]\nfn t() {\n    assert!(rows()[2].iter().all(|r| r.ok && r.n != 0));\n    assert!(f().iter().all(|x| x.0 != 1 && x.1 != 2));\n}\n";
        assert_eq!(hits(indexed), [(3, "all-unguarded")]);
        let mixed = "#[test]\nfn t() {\n    assert!(f().iter().all(|x| x.0 != 1 && x.1 > 2));\n}\n";
        assert_eq!(hits(mixed), [(3, "all-unguarded")]);
    }

    #[test]
    fn mutation_checks_distinguish_locals_from_fields() {
        assert!(!may_change(b"other. xs = next();", b"xs", 0, false));
        assert!(!may_change(b"other:: xs = next();", b"xs", 0, false));
        assert!(may_change(b"xs = next();", b"xs", 0, false));
        assert!(!may_change(b"use_it(&mut other.xs);", b"xs", 0, false));
        assert!(may_change(b"use_it(&mut xs);", b"xs", 0, false));
        assert!(!may_change(b"other.xs.push(1);", b"xs", 0, false));
        assert!(may_change(b"xs.push(1);", b"xs", 0, false));
        assert!(may_change(b"let _ = 0..xs.drain(..);", b"xs", 0, false));
        assert!(may_change(b"let _ = 0..=xs.drain(..).count();", b"xs", 0, false));
        assert!(may_shrink(b"holder.other.xs.clear();", b"other.xs", 0));
    }

    #[test]
    fn census_round_trips_look_up_the_entry() {
        let census = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let fixed = "#[test]\nfn t() {\n    for expected in CASES {\n        assert_eq!(lookup(\"baseline\"), expected);\n    }\n}\n";
        assert_eq!(census(fixed), [], "a lookup of a fixed key is not a round trip of the entry");
        let cast = "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(lookup(k as usize), k);\n    }\n}\n";
        assert_eq!(census(cast), [(2, "census")], "a cast of the entry is still the entry");
        let fixed_cast = "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(lookup(FIXED as usize), k);\n    }\n}\n";
        assert_eq!(census(fixed_cast), [], "a cast of a fixed key");
        let one_word = "#[test]\nfn t() {\n    let kasusize = 3;\n    for k in KEYS {\n        assert_eq!(lookup(kasusize), k);\n    }\n}\n";
        assert_eq!(census(one_word), [], "a fixed local spelled like a cast of the entry");
        let field =
            "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(lookup(config.k), k);\n        assert_eq!(lookup(keys::k), k);\n    }\n}\n";
        assert_eq!(census(field), [], "a field or path named like the binding is a fixed key");
        let derived = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(Kind::from_id(k.id()), Some(k));\n    }\n}\n";
        assert_eq!(census(derived), [(2, "census")]);
        let successor = "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(1 + lookup(k), k);\n    }\n}\n";
        assert_eq!(census(successor), [], "arithmetic before the lookup checks a successor, not a round trip");
    }

    #[test]
    fn census_loops_over_whole_tables_are_reported() {
        let census = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let consts = "#[test]\nfn t() {\n    for c in COLORS.iter() {\n        assert!(!c.name.is_empty());\n    }\n}\n";
        assert_eq!(census(consts), [(2, "census")]);
        let round = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(Kind::from_id(k.id()), Some(k));\n    }\n}\n";
        assert_eq!(census(round), [(2, "census")]);
        let call = "#[test]\nfn t() {\n    for p in builtin_presets() {\n        assert!(lookup(&p.name).is_some());\n    }\n}\n";
        assert_eq!(census(call), [(2, "census")]);
        let all = "#[test]\nfn t() {\n    assert!(Swatch::iter().all(|s| s.rgb().is_some()));\n}\n";
        assert_eq!(census(all), [(2, "census")]);
        let behavior = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(apply(k, 2), 4);\n    }\n}\n";
        assert_eq!(census(behavior), [], "a computed result for each entry is a real check");
        let mixed = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some());\n        assert_eq!(blend(c), WHITE);\n    }\n}\n";
        assert_eq!(census(mixed), [], "one real assertion in the loop keeps it");
        let joined = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some() && blend(c) == WHITE);\n    }\n    assert!(Swatch::iter().all(|s| s.rgb().is_some() && s.rgb() != BLACK));\n}\n";
        assert_eq!(census(joined), [], "a presence guard joined to a real check");
        let both = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some() && !c.name.is_empty());\n    }\n}\n";
        assert_eq!(census(both), [(2, "census")]);
        let few = "#[test]\nfn t() {\n    for c in COLORS.iter().take(2) {\n        assert!(c.is_some());\n    }\n    for c in &COLORS[..2] {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census(few), [], "a few representative entries");
        let expected = "#[test]\nfn t() {\n    for case in CASES {\n        assert_eq!(parse(case.input), case.expected);\n        assert_eq!(sparse(case), case);\n    }\n}\n";
        assert_eq!(census(expected), [], "an expected value written in the table, and a name that only ends in parse");
        let helper = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some());\n        check_render(c);\n    }\n}\n";
        assert_eq!(census(helper), [], "an asserting helper in the loop");
        let local = "#[test]\nfn t() {\n    for x in xs.iter() {\n        assert!(x.is_some());\n    }\n}\n";
        assert_eq!(census(local), [], "a local collection is not a table");
        let allowed = "// test-lint: allow census every command needs a menu path\n#[test]\nfn t() {\n    for c in COMMANDS {\n        assert!(menu(c).is_some());\n    }\n}\n";
        assert_eq!(census(allowed), []);
        for ne in ["assert_ne!(Kind::from_id(k.id()), Some(k))", "debug_assert_ne!(lookup(k), k)", "prop_assert_ne!(Kind::parse(k.name()), Ok(k))"] {
            let rejects = format!("#[test]\nfn t() {{\n    for k in Kind::ALL {{\n        {ne};\n    }}\n}}\n");
            assert_eq!(census(&rejects), [], "an inequality is not a round trip: {ne}");
        }
        let borrowed = "#[test]\nfn t() {\n    for k in &Kind::ALL {\n        assert_eq!(Kind::from_id(k.id()).as_ref(), Some(k));\n    }\n}\n";
        assert_eq!(census(borrowed), [(2, "census")]);
        let both_all = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| c.is_some()) && LABELS.iter().all(|s| !s.is_empty()));\n}\n";
        assert_eq!(census(both_all), [(2, "census")]);
        let either = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| c.is_some()) || actual == expected);\n}\n";
        assert_eq!(census(either), [(2, "census")], "an || lets the presence branch pass alone");
        let long = format!(
            "#[test]\nfn t() {{\n    assert!(COLORS.iter().all(|c| c.is_some()){});\n}}\n",
            "&&COLORS.iter().all(|c|c.is_some())".repeat(200)
        );
        assert_eq!(census(&long), [], "a chain deeper than the limit is not judged");
        let inner = "#[test]\nfn t() {\n    for a in COLORS.iter().map(|c| c.aliases.iter().filter_map(|a| a.id()).next()) {\n        assert!(a.is_some());\n    }\n}\n";
        assert_eq!(census(inner), [(2, "census")]);
        let accented = "#[test]\nfn t() {\n    for c in COLORS.iter().clonés() {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census(accented), [(2, "census")], "a non-ASCII method name is read without panicking");
        let nested = "#[test]\nfn t() {\n    assert!(COLORS.iter().map(|c| c.parts.iter().all(|p| p.ok)).all(|c| c.is_some()));\n}\n";
        assert_eq!(census(nested), [(2, "census")]);
        let wrapped = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(Some(Kind::parse(k.name()).unwrap()), Some(k));\n    }\n}\n";
        assert_eq!(census(wrapped), [(2, "census")]);
        let derived = "#[test]\nfn t() {\n    for n in COUNTS {\n        assert_eq!(parse(&src(n)).unwrap().children.len(), n);\n    }\n}\n";
        assert_eq!(census(derived), [], "a value derived from the parsed entry is a real check");
        let unwrapped = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(Kind::parse(k.name()).unwrap(), k);\n    }\n}\n";
        assert_eq!(census(unwrapped), [(2, "census")]);
        let all_joined = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| c.is_some()) && actual == expected);\n}\n";
        assert_eq!(census(all_joined), [], "an .all(…) presence check joined to a real check");
        let subsets = "#[test]\nfn t() {\n    for c in COLORS.iter().filter_map(|c| c.alt) {\n        assert!(c.is_some());\n    }\n    for c in COLORS.iter().take_while(|c| c.light) {\n        assert!(c.is_some());\n    }\n    for c in COLORS.iter().skip_while(|c| c.light) {\n        assert!(c.is_some());\n    }\n    for c in COLORS.iter().map_while(|c| c.alt) {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census(subsets), [], "subset adapters pick a few entries");
    }

    #[test]
    fn census_skips_derived_lookups_and_deep_nesting() {
        let census = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let offset = "#[test]\nfn t() {\n    for n in COUNTS {\n        assert_eq!(offset + lookup(n).unwrap(), n);\n    }\n}\n";
        assert_eq!(census(offset), [], "an operator before the lookup derives a value");
        let referenced = "#[test]\nfn t() {\n    for n in COUNTS {\n        assert_eq!(mask & lookup(n).unwrap(), n);\n    }\n}\n";
        assert_eq!(census(referenced), [], "a bitwise and before the lookup derives a value");
        let qualified = "#[test]\nfn t() {\n    for k in Kind::ALL {\n        assert_eq!(Kind::parse(k.name()).unwrap(), k);\n    }\n}\n";
        assert_eq!(census(qualified), [(2, "census")]);
        let deep =
            format!("#[test]\nfn t() {{\n    for c in COLORS {{\n        assert!({}c.is_some(){});\n    }}\n}}\n", "(".repeat(66), ")".repeat(66));
        assert_eq!(census(&deep), [], "nesting deeper than the limit is not judged");
    }

    #[test]
    fn census_skips_loops_bounded_by_zip_or_flat_map() {
        let census = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let zipped = "#[test]\nfn t() {\n    for (c, l) in COLORS.iter().zip(labels.iter().take(2)) {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census(zipped), [], "a bounded iterator zipped in bounds the loop");
        let ranged = "#[test]\nfn t() {\n    for (c, i) in COLORS.iter().zip(0..2) {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census(ranged), [], "a range zipped in bounds the loop");
        for range in ["0..", "0..,", "(0..)", "((0..)),", "std::iter::repeat(0..2)"] {
            let open = format!("#[test]\nfn t() {{\n    for (c, i) in COLORS.iter().zip({range}) {{\n        assert!(c.is_some());\n    }}\n}}\n");
            assert_eq!(census(&open), [(2, "census")], "an open-ended range zipped in visits every entry: {range}");
        }
        let flat = "#[test]\nfn t() {\n    for e in GROUPS.iter().flat_map(|g| g.es.iter().take(1)) {\n        assert!(e.is_some());\n    }\n}\n";
        assert_eq!(census(flat), [], "a bounded iterator returned by flat_map bounds the loop");
    }

    #[test]
    fn census_counts_rejections_and_helpers_as_checks() {
        let census_in = |src: &str, ctx: &Ctx| hits_in("crates/x/src/tests.rs", src, ctx).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let rejected = "#[test]\nfn t() {\n    for case in CASES {\n        assert!(parse(case.valid).is_ok());\n        parse(case.invalid).unwrap_err();\n    }\n    for case in CASES {\n        assert!(parse(case.valid).is_ok());\n        parse(case.invalid).expect_err(\"rejects\");\n    }\n}\n";
        assert_eq!(census_in(rejected, &ctx()), [], "an unwrap_err or expect_err in the loop checks a rejection");
        let spaced = "#[test]\nfn t() {\n    for case in CASES {\n        assert!(parse(case.valid).is_ok());\n        parse(case.invalid).unwrap_err ();\n    }\n    for case in CASES {\n        assert!(parse(case.valid).is_ok());\n        parse(case.invalid).expect_err (\"rejects\");\n    }\n}\n";
        assert_eq!(census_in(spaced, &ctx()), [], "whitespace inside the rejection call");
        let all_rejects = "#[test]\nfn t() {\n    assert!(CASES.iter().all(|c| parse(c.bad).unwrap_err().contains(\"bad\")));\n    assert!(CASES.iter().all(|c| parse(c.bad).expect_err(\"rejects\").contains(\"bad\")));\n}\n";
        assert_eq!(census_in(all_rejects, &ctx()), [], "an unwrap_err or expect_err in the .all(…) predicate checks a rejection");
        let skips = "#[test]\nfn t() {\n    assert!(CASES.iter().all(|c| c.is_some() || parse(c.bad).unwrap_err().contains(\"bad\")));\n}\n";
        assert_eq!(census_in(skips, &ctx()), [(2, "census")], "a rejection after a presence check on an || can be skipped");
        let first = "#[test]\nfn t() {\n    assert!(parse(invalid).unwrap_err().contains(\"bad\") || CASES.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(first, &ctx()), [], "a rejection on the left of an || always runs");
        let and_rejects = "#[test]\nfn t() {\n    assert!(CASES.iter().all(|c| c.is_some()) && parse(invalid).unwrap_err().is_empty());\n}\n";
        assert_eq!(census_in(and_rejects, &ctx()), [], "a rejection on the other side of an && always runs");
        let broken = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some());\n        break;\n    }\n}\n";
        assert_eq!(census_in(broken, &ctx()), [], "a break can end the loop before the last entry");
        assert_eq!(census_in(&broken.replace("        break;\n", ""), &ctx()), [(2, "census")]);
        let only_ok = "#[test]\nfn t() {\n    for case in CASES {\n        assert!(parse(case.valid).is_ok());\n    }\n}\n";
        assert_eq!(census_in(only_ok, &ctx()), [(2, "census")]);
        let all_helper = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| exercise(c).is_some()));\n}\nfn exercise(c: &Color) -> Option<()> {\n    assert_eq!(blend(c), WHITE);\n    Some(())\n}\n";
        let files = [("crates/x/src/tests.rs".to_owned(), all_helper.to_owned())];
        let with_helpers = Ctx { helpers: asserting_helpers(&files), ..ctx() };
        assert_eq!(census_in(all_helper, &with_helpers), [], "an asserting helper in the .all(…) predicate");
        assert_eq!(census_in(all_helper, &ctx()), [(2, "census")], "a predicate whose call does not assert");
        let message =
            "#[test]\nfn t() {\n    for case in CASES {\n        assert!(parse(case.valid).is_ok(),\"{:?}\", probe().unwrap_err());\n    }\n}\n";
        assert_eq!(census_in(message, &ctx()), [(2, "census")], "an unwrap_err in a failure message runs only after a failure");
        let skipped = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| c.is_some()) || verify_fallback());\n}\n";
        assert_eq!(census_in(skipped, &ctx()), [(2, "census")], "a helper on the other side of an || can be skipped");
        let inner = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| c.is_some() || verify_fallback(c).is_some()));\n}\n";
        assert_eq!(census_in(inner, &ctx()), [(2, "census")], "a helper inside the predicate behind an || can be skipped");
        let outer = "#[test]\nfn t() {\n    assert!(verify_entry() || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(outer, &ctx()), [], "a helper on the left of an outer || always runs");
        let in_message = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.is_some(), \"{:?}\", verify_entry(c));\n    }\n}\n";
        assert_eq!(census_in(in_message, &ctx()), [(2, "census")], "a helper in a failure message runs only after a failure");
        let first = "#[test]\nfn t() {\n    assert!(COLORS.iter().all(|c| verify_entry(c) || c.is_some()));\n}\n";
        assert_eq!(census_in(first, &ctx()), [], "a helper on the left of an || always runs");
        let generic = all_helper.replace("exercise(c)", "exercise::<Color>(c)");
        assert_eq!(census_in(&generic, &with_helpers), [], "a helper called with a turbofish");
        let enforced = "#[test]\nfn t() {\n    for case in CASES {\n        assert!(!case.is_empty());\n        let Ok(_) = parse(case) else { panic!(\"parse failed\") };\n    }\n}\n";
        assert_eq!(census_in(enforced, &ctx()), [(2, "census")], "a panic that only enforces success");
        let mapped = "#[test]\nfn t() {\n    assert!(COLORS.iter().map(|c| { verify_entry(c); c }).all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(mapped, &ctx()), [], "a helper in the .all(…) receiver runs for every entry");
        assert_eq!(census_in(&mapped.replace("verify_entry(c); ", ""), &ctx()), [(2, "census")]);
        let sourced = "#[test]\nfn t() {\n    for c in COLORS.iter().map(|c| { verify_entry(c); c }) {\n        assert!(c.is_some());\n    }\n}\n";
        assert_eq!(census_in(sourced, &ctx()), [], "a helper in the loop source runs for every entry");
        assert_eq!(census_in(&sourced.replace("verify_entry(c); ", ""), &ctx()), [(2, "census")]);
        let refused = "#[test]\nfn t() {\n    for case in CASES {\n        assert!(!parse(case.invalid).is_ok());\n    }\n    for case in CASES {\n        assert!(!lookup(case.missing).is_some());\n    }\n}\n";
        assert_eq!(census_in(refused, &ctx()), [], "a negated is_ok or is_some checks a rejection");
        let filled = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(!c.name.is_empty());\n    }\n}\n";
        assert_eq!(census_in(filled, &ctx()), [(2, "census")]);
    }

    #[test]
    fn census_counts_a_helper_on_the_left_of_an_or_only_when_it_always_runs() {
        let census_in = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let guarded = "#[test]\nfn t() {\n    assert!((ready && verify_entry()) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(guarded), [(2, "census")], "a helper behind an && on the left is skipped when ready is false");
        let arm = "#[test]\nfn t() {\n    assert!((if ready { verify_entry() } else { false }) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(arm), [(2, "census")], "a helper in one arm of an if on the left is skipped when ready is false");
        let scrutinee = "#[test]\nfn t() {\n    assert!((if verify_entry() { true } else { false }) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(scrutinee), [], "the condition of an if on the left always runs");
        let block = "#[test]\nfn t() {\n    assert!(({ verify_entry(); false }) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(block), [], "a plain block on the left always runs its statements");
        let block_if = "#[test]\nfn t() {\n    assert!(({ if ready { verify_entry(); } false }) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(block_if), [(2, "census")], "a helper in an if inside a block on the left can be skipped");
        let after_if =
            "#[test]\nfn t() {\n    assert!(({ if ready { setup(); } verify_entry(); false }) || COLORS.iter().all(|c| c.is_some()));\n}\n";
        assert_eq!(census_in(after_if), [], "a helper after an if statement in the block always runs");
    }

    #[test]
    fn census_fails_the_check() {
        let census = "#[test]\nfn t() {\n    for c in COLORS {\n        assert!(c.name.starts_with('a'));\n    }\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", census, &ctx());
        assert_eq!(hits.iter().map(|h| h.rule).collect::<Vec<_>>(), [Rule::Census]);
        assert!(finish(&hits, 0, 1, "base").is_err(), "census fails the check");
        assert_eq!(Rule::from_id("census"), Some(Rule::Census));
    }

    #[test]
    fn all_equality_guards_match_each_receiver() {
        for assertion in ["assert_eq", "debug_assert_eq", "prop_assert_eq"] {
            for operand in ["xs", "&xs", "xs.as_slice()", "&xs.as_slice()", "xs[..]", "&xs[..]"] {
                for literal in ["[1]", "[1, 2,]", "[1; 2]", "vec![1, 2]", "vec![1; 2]", "[\"[;]\", name]"] {
                    for (left, right) in [(operand, literal), (literal, operand)] {
                        let src = format!(
                            "#[test]\nfn t() {{\n    {assertion}!({left}, {right}, \"items\");\n    assert!(xs.iter().all(|x| valid(x)));\n    assert!(ys.iter().all(|x| valid(x)));\n}}\n"
                        );
                        assert_eq!(hits(&src), [(5, "all-unguarded")], "{assertion}!({left}, {right})");
                        let combined = src.replace("valid(x)));\n    assert!(ys", "valid(x)) && ys");
                        assert_eq!(hits(&combined), [(4, "all-unguarded")], "another receiver in the same condition");
                    }
                }
            }
        }
    }

    #[test]
    fn all_equality_guards_require_non_empty_literals() {
        for expected in ["[]", "[1; 0]", "vec![]", "vec![1; 0]", "expected", "items()", "[1].map(f)", "vec![1].clone()"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!(xs, {expected});\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(4, "all-unguarded")], "{expected}");
        }
        for operand in ["ys", "xs_other", "other.xs", "other::xs", "xs()", "xs.filter(f)", "xs.iter().filter(f).collect()", "xs[1..]", "&&xs"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({operand}, [1]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(4, "all-unguarded")], "{operand}");
        }
    }

    #[test]
    fn all_equality_guards_require_earlier_compared_operands_in_the_test() {
        for assertion in ["assert_ne", "debug_assert_ne", "prop_assert_ne"] {
            let src = format!("#[test]\nfn t() {{\n    {assertion}!(xs, [1]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(4, "all-unguarded")], "{assertion}");
        }
        let later = "#[test]\nfn t() {\n    assert!(xs.iter().all(|x| valid(x)));\n    assert_eq!(xs, [1]);\n}\n";
        assert_eq!(hits(later), [(3, "all-unguarded")]);
        let outside = "fn helper() { assert_eq!(xs, [1]); }\n#[test]\nfn t() {\n    assert!(xs.iter().all(|x| valid(x)));\n}\n";
        assert_eq!(hits(outside), [(4, "all-unguarded")]);
        let message = "#[test]\nfn t() {\n    assert_eq!(a, b, \"items {:?} {:?}\", xs, [1]);\n    assert!(xs.iter().all(|x| valid(x)));\n}\n";
        assert_eq!(hits(message), [(4, "all-unguarded")]);
    }

    #[test]
    fn all_skips_conjunctions_of_not_equal_comparisons() {
        for predicate in [
            "|(id, _)| id != \"action.batch\" && id != \"flattener.preview\"",
            "|x| x.0 != 1 && x.1 != 2",
            "|x| x != 1 && x != 2 && x != 3",
            "|x| (x != 1) && ((x != 2) && x != 3)",
            "|x| value(x) != expected(1, 2) && *x != 3",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert!(names.iter().all({predicate}));\n}}\n");
            assert_eq!(hits(&src), [], "{predicate}");
            let mixed = src.replace("));\n", ") && ys.iter().all(|y| valid(y)));\n");
            assert_eq!(hits(&mixed), [(3, "all-unguarded")], "another positive predicate beside {predicate}");
        }
    }

    #[test]
    fn all_reports_conjunctions_with_other_predicates() {
        for predicate in [
            "|x| x != 1 && x == 2",
            "|x| x != 1 && x < 2",
            "|x| x.0 != 1 && x.1 > 2",
            "|x| x != 1 && valid(x)",
            "|x| valid(x) && x != 1",
            "|x| x != 1 || x != 2",
            "|x| x != 1 && x != 2 || x != 3",
            "|x| x != 1 && (x != 2 || x != 3)",
            "|x| (x != 1 && x > 2) && x != 3",
            "|x| valid(x != 1) && x != 2",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert!(names.iter().all({predicate}));\n}}\n");
            assert_eq!(hits(&src), [(3, "all-unguarded")], "{predicate}");
        }
    }

    #[test]
    fn all_skips_only_whole_negations_and_not_equal_conjunctions() {
        for predicate in [
            "|x| !x.contains(\"lost\")",
            "|x| !blocked!(x)",
            "|x| !(blocked(x) && invalid(x))",
            "|x| !a(x) && !b(x)",
            "|x| !a(x) && x != 1",
            "|x| x != 1 && (!a(x) && !(b(x)))",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert!(xs.iter().all({predicate}));\n}}\n");
            assert_eq!(hits(&src), [], "{predicate}");
        }
        for predicate in [
            "|x| !blocked(x) && valid(x)",
            "|x| valid(x) && !blocked(x)",
            "|x| !a(x) || b(x)",
            "|x| !a(x) == b(x)",
            "|x| (!a(x) == b(x)) && x != 1",
            "|x| !a(x) && (!b(x) || c(x))",
            "|x| !a(x) ^ b(x)",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert!(xs.iter().all({predicate}));\n}}\n");
            assert_eq!(hits(&src), [(3, "all-unguarded")], "{predicate}");
        }
    }

    #[test]
    fn all_skips_locally_bound_non_empty_arrays() {
        for binding in [
            "let xs = [1, 2];",
            "let mut xs = [1, 2];",
            "let xs: [u8; 2] = [1, 2];",
            "let mut xs: [u8; 2] = [1, 2];",
            "let xs = [1; 2];",
            "let xs = [[1, 2], [3, 4]];",
            "let xs = [\"[\", \";\", \"bad ] brackets [\"].map(|s| s.trim());",
            "let xs = [1, 2].map(|x| { let pair = [x, x]; pair });",
            "let xs /* items */ : [u8; 2] = [1, 2] . map (|x| x + 1);",
        ] {
            for method in ["iter", "into_iter"] {
                let src = format!("#[test]\nfn t() {{\n    {binding}\n    assert!(xs.{method}().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [], "{binding} through {method}");
                let mixed = src.replace("valid(x)))", "valid(x)) && ys.iter().all(|y| valid(y)))");
                assert_eq!(hits(&mixed), [(4, "all-unguarded")], "another collection beside {binding}");
            }
        }
    }

    #[test]
    fn all_reports_empty_arrays_and_other_initializers() {
        for value in [
            "[]",
            "[1; 0]",
            "[1; 0].map(|x| x + 1)",
            "vec![]",
            "vec![1; 0]",
            "vec![1; n]",
            "items()",
            "items().collect()",
            "items().collect::<Vec<_>>()",
            "(0..0).collect::<Vec<_>>()",
            "(3..1).collect::<Vec<_>>()",
            "(0..n).collect::<Vec<_>>()",
            "(0..).take(3).collect::<Vec<_>>()",
            "[1, 2].iter().filter(|x| keep(x)).collect::<Vec<_>>()",
            "[1, 2].into_iter().zip(ys).collect::<Vec<_>>()",
            "[None::<u8>].into_iter().collect::<Option<Vec<_>>>()",
            "[Err::<u8, E>(error())].into_iter().collect::<Result<Vec<_>, E>>()",
            "[1, 2].into_iter().collect()",
            "[1, 2].into_iter().collect::<Items>()",
            "[1, 2].into_iter().collect::<unknown::Vec<_>>()",
        ] {
            for binding in [format!("let xs = {value};"), format!("let mut xs = {value};"), format!("let xs: [u8; 0] = {value};")] {
                let src = format!("#[test]\nfn t() {{\n    {binding}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [(4, "all-unguarded")], "{binding}");
            }
        }
    }

    #[test]
    fn all_array_bindings_match_only_plain_preceding_local_names() {
        for (binding, receiver) in [
            ("let xs_other = [1, 2];", "xs"),
            ("let other_xs = [1, 2];", "xs"),
            ("let (xs, ys) = ([1, 2], items());", "xs"),
            ("let xs = [1, 2]; let xs = items();", "xs"),
            ("let xs = [1, 2];", "other.xs"),
            ("let xs = [1, 2];", "other::xs"),
            ("let xs = [1, 2];", "xs()"),
        ] {
            let src = format!("#[test]\nfn t() {{\n    {binding}\n    assert!({receiver}.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(4, "all-unguarded")], "{binding} with {receiver}");
        }
        let later = "#[test]\nfn t() {\n    assert!(xs.iter().all(|x| valid(x)));\n    let xs = [1, 2];\n}\n";
        assert_eq!(hits(later), [(3, "all-unguarded")], "a later binding does not initialize the receiver");
        let outside = "fn helper() { let xs = [1, 2]; }\n#[test]\nfn t() {\n    assert!(xs.iter().all(|x| valid(x)));\n}\n";
        assert_eq!(hits(outside), [(4, "all-unguarded")], "a binding outside the test does not count");
    }

    #[test]
    fn all_direct_array_literals_must_be_non_empty() {
        for method in ["iter", "into_iter"] {
            for array in ["[]", "[1; 0]", "[items(); 0]", "[1; 0usize]"] {
                let src = format!("#[test]\nfn t() {{\n    assert!({array}.{method}().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [(3, "all-unguarded")], "{array} through {method}");
            }
            for array in ["[1]", "[1, 2]", "[1; 2]", "[[1; 0]]", "[\"[;]\"]"] {
                let src = format!("#[test]\nfn t() {{\n    assert!({array}.{method}().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [], "{array} through {method}");
            }
        }
    }

    #[test]
    fn all_skips_mapped_arrays_of_named_rectangles() {
        for (name, labels, message) in [
            ("chips", "[\"Color (, or Shift+,)\", \"Gradient (. or Shift+.)\", \"None (/)\"]", "one line"),
            ("modes", "[\"Draw Normal (Shift+D)\", \"Draw Behind (Shift+D)\", \"Draw Inside (Shift+D)\"]", "side by side"),
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let {name} = {labels}.map(|label| named_rect(&nodes, label));\n    assert!({name}.iter().all(|r| (r.top() - {name}[0].top()).abs() < 0.5), \"{message}: {{{name}:?}}\");\n}}\n"
            );
            assert_eq!(hits(&src), [], "{name}");
            let empty = src.replace(labels, "[]");
            assert_eq!(hits(&empty), [(4, "all-unguarded")], "an empty {name} still passes vacuously");
        }
    }

    #[test]
    fn all_skips_bindings_with_sized_initializers() {
        let consts = "const N: usize = 3;\nconst NONE: usize = 0;\n";
        for binding in [
            "let xs = vec![1, 2];",
            "let mut xs = vec![[1, 2]; 2];",
            "let xs: Vec<_> = [1, 2].into_iter().collect();",
            "let xs = [1, 2].map(|x| x + 1).map(|x| x + 1);",
            "let xs: Vec<u8> = [1, 2].iter().copied().rev().collect();",
            "let xs: Vec<Px> = (0..40u8).map(|n| px(n)).collect();",
            "let xs = (1..=3).collect::<Vec<_>>();",
            "let xs = (-2..1).step_by(2).collect::<Vec<_>>();",
            "let xs: Vec<_> = (0..N).collect();",
            "let xs: Vec<_> = [1, 2].into_iter().collect::<Vec<_>>().into_iter().collect();",
            "let xs = [0.0; N];",
            "let xs: [u8; 3] = items();",
            "let xs: [u8; N] = items();",
        ] {
            let src = format!("{consts}#[test]\nfn t() {{\n    {binding}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [], "{binding}");
            let cleared = src.replace("\n    assert!", "\n    xs.clear();\n    assert!");
            assert_eq!(hits(&cleared), [(7, "all-unguarded")], "{binding} then cleared");
        }
        for binding in [
            "let xs = (0..NONE).collect::<Vec<_>>();",
            "let xs = [0.0; NONE];",
            "let xs: [u8; NONE] = [1];",
            "let xs = (0..M).collect::<Vec<_>>();",
            "let xs = [None::<u8>].into_iter().collect::<Option<Vec<_>>>();",
            "let xs = [Err::<u8, E>(error())].into_iter().collect::<Result<Vec<_>, E>>();",
            "let xs: Option<Vec<u8>> = [1].into_iter().collect();",
            "let xs: Result<Vec<u8>, E> = [1].into_iter().collect();",
            "let xs = [1, 2].into_iter().collect();",
            "let xs: Items = [1, 2].into_iter().collect();",
            "let xs: Vec<_> = [1, 2].into_iter().collect().clone();",
            "let xs: Vec<_> = [1, 2].into_iter().collect().into_iter().collect();",
            "let xs: Vec<_> = [None::<u8>].into_iter().collect::<Option<Vec<_>>>().into_iter().collect();",
            "let xs: Vec<_> = [1, 2].into_iter().collect::<Items>();",
        ] {
            let src = format!("{consts}#[test]\nfn t() {{\n    {binding}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(6, "all-unguarded")], "{binding}");
        }
        for later in [
            "xs.retain(|x| keep(x));",
            "xs = items();",
            "take(&mut xs);",
            "xs.truncate(0);",
            "xs.pop();",
            "xs.resize(0, 0);",
            "xs.resize_with(0, f);",
            "xs.pop_front();",
            "xs.pop_back();",
            "xs.unknown_method_that_may_shrink();",
            "xs . unknown::<T>();",
        ] {
            let src = format!("#[test]\nfn t() {{\n    let mut xs = vec![1, 2];\n    {later}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(5, "all-unguarded")], "{later}");
        }
        for op in ["+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="] {
            let src =
                format!("#[test]\nfn t() {{\n    let mut xs = vec![1, 2];\n    xs {op} other;\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [(5, "all-unguarded")], "{op}");
        }
        for later in [
            "xs[0] = 5; use_it(&xs);",
            "xs[1] = 5; use_it(&xs);",
            "use_it(&xs);",
            "use_it(xs);",
            "use_it(xs == other);",
            "match other { xs => use_it(xs), _ => () };",
            "xs.push(3); xs.push_back(4); xs.push_front(5); xs.insert(0, 6); xs.extend(other);",
            "xs.sort(); xs.sort_by(f); xs.sort_by_key(f); xs.sort_unstable(); xs.reverse();",
            "use_it(xs.iter()); use_it(xs.iter_mut()); use_it(xs.into_iter());",
            "use_it(xs.len()); use_it(xs.is_empty()); use_it(xs.contains(&1));",
            "use_it(xs.get(0)); use_it(xs.get_mut(0)); use_it(xs.first()); use_it(xs.last());",
            "use_it(xs.first_mut()); use_it(xs.last_mut()); use_it(xs.as_slice()); use_it(xs.as_ref());",
            "use_it(xs.clone()); use_it(xs.to_vec()); use_it(xs.windows(2)); use_it(xs.chunks(2));",
            "use_it(xs.binary_search(&1)); use_it(xs.starts_with(&[1])); use_it(xs.ends_with(&[2]));",
            "use_it(xs.map(f)); use_it(xs.concat()); use_it(xs.join(sep)); use_it(xs.keys()); use_it(xs.values());",
        ] {
            let src = format!("#[test]\nfn t() {{\n    let mut xs = vec![1, 2];\n    {later}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [], "{later}");
        }
    }

    #[test]
    fn all_collects_require_known_collection_targets() {
        for target in [
            "Vec<_>",
            "std::vec::Vec<_>",
            "VecDeque<_>",
            "std::collections::VecDeque<_>",
            "HashSet<_>",
            "std::collections::HashSet<_>",
            "BTreeSet<_>",
            "std::collections::BTreeSet<_>",
            "HashMap<_, _>",
            "std::collections::HashMap<_, _>",
            "BTreeMap<_, _>",
            "std::collections::BTreeMap<_, _>",
            "BinaryHeap<_>",
            "std::collections::BinaryHeap<_>",
            "LinkedList<_>",
            "std::collections::LinkedList<_>",
            "String",
            "std::string::String",
            "Box<[_]>",
            "std::boxed::Box<[_]>",
        ] {
            let source = if target.contains("Map") { "[(1, 2)]" } else { "['a', 'b']" };
            for binding in [
                format!("let xs = {source}.into_iter().collect::<{target}>();"),
                format!("let xs: {target} = {source}.into_iter().collect();"),
                format!("let xs = {source}.into_iter().collect::<{target}>().into_iter().collect::<Vec<_>>();"),
            ] {
                let src = format!("#[test]\nfn t() {{\n    {binding}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [], "{binding}");
            }
        }
    }

    #[test]
    fn all_skips_collections_every_pass_of_a_sized_loop_fills() {
        for (source, fill) in [
            ("[1, 2, 3]", "xs.push(i);"),
            ("0..3", "xs.push(i);"),
            ("[[0, 1], [1, 0]]", "let s = Fill { a: 1 }.span(i);\n        xs.push(s);"),
            ("[1, 2].iter().enumerate()", "for j in items() { use_it(j); }\n        xs.insert(i);"),
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut xs = vec![];\n    for i in {source} {{\n        {fill}\n    }}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n"
            );
            let line = src.lines().position(|l| l.contains("assert!")).map_or(0, |p| p + 1);
            assert_eq!(hits(&src), [], "{source}: {fill}");
            let after = src.replace("\n    assert!", "\n    xs.clear();\n    assert!");
            assert_eq!(hits(&after), [(line + 1, "all-unguarded")], "{source} then cleared");
        }
        for (source, fill) in [
            ("items()", "xs.push(i);"),
            ("0..0", "xs.push(i);"),
            ("0..n", "xs.push(i);"),
            ("[1, 2]", "if keep(i) { xs.push(i); }"),
            ("[1, 2]", "if !keep(i) { continue; }\n        xs.push(i);"),
            ("[1, 2]", "let v = get(i)?;\n        xs.push(v);"),
            ("[1, 2]", "ys.iter().for_each(|y| xs.push(*y));"),
            ("[1, 2]", "ys.push(i);"),
            ("[1, 2]", "let mut xs = vec![];\n        xs.push(i);"),
            ("[1, 2].iter().filter(|x| keep(x))", "xs.push(i);"),
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut xs = vec![];\n    for i in {source} {{\n        {fill}\n    }}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n"
            );
            let line = src.lines().position(|l| l.contains("assert!")).map_or(0, |p| p + 1);
            assert_eq!(hits(&src), [(line, "all-unguarded")], "{source}: {fill}");
        }
        let nested = "#[test]\nfn t() {\n    let mut xs = vec![];\n    if ready() {\n        for i in [1, 2] {\n            xs.push(i);\n        }\n    }\n    assert!(xs.iter().all(|x| valid(x)));\n}\n";
        assert_eq!(hits(nested), [(9, "all-unguarded")], "a loop that may not run");
    }

    #[test]
    fn all_skips_fields_the_file_declares_as_arrays() {
        let test = "#[test]\nfn t() {\n    let c = parse();\n    assert!(c.rgb.iter().all(|v| (0.0..=1.0).contains(v)));\n}\n";
        for decl in [
            "struct C { rgb: [f32; 3] }\n",
            "const N: usize = 3;\nstruct C { pub rgb: [f32; N], alpha: Option<f32> }\n",
            "struct C { rgb: [f32; 3] }\nfn c() -> C { C { rgb: rgb_of(\"x\"), alpha: 1 } }\n",
        ] {
            let src = format!("{decl}{test}");
            let line = src.lines().position(|l| l.contains("assert!")).map_or(0, |p| p + 1);
            assert_eq!(hits(&src), [], "{decl}");
            let other = format!("{decl}struct D {{ rgb: Vec<f32> }}\n{test}");
            assert_eq!(hits(&other), [(line + 1, "all-unguarded")], "another struct's rgb can be empty");
        }
        for decl in
            ["struct C { rgb: [f32; 0] }\n", "struct C { rgb: &'static [f32] }\n", "struct C { rgb: [f32; LEN] }\n", "struct C { other: [f32; 3] }\n"]
        {
            let src = format!("{decl}{test}");
            assert_eq!(hits(&src), [(5, "all-unguarded")], "{decl}");
        }
        for other in ["std::vec::Vec<f32>", "Pixels", "u8", "(f32, f32)", "T"] {
            let src = format!("struct C {{ rgb: [f32; 3] }}\nstruct D {{ rgb: {other} }}\n{test}");
            assert_eq!(hits(&src), [(6, "all-unguarded")], "another struct's rgb is {other}");
        }
        let local = "struct C { rgb: [f32; 3] }\n#[test]\nfn t() {\n    let rgb = parse();\n    assert!(rgb.iter().all(|v| valid(v)));\n}\n";
        assert_eq!(hits(local), [(5, "all-unguarded")], "a local name is not the field");
    }

    #[test]
    fn all_equality_guards_follow_methods_that_keep_items() {
        for operand in [
            "xs.clone()",
            "xs.iter().map(|l| l.0).collect()",
            "xs.iter().copied().collect::<Vec<_>>().into_iter().collect()",
            "xs.iter().map(|l| l.0).collect::<Vec<_>>()",
            "&xs.iter().copied().rev().collect::<Vec<u8>>()",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({operand}, vec![0, 7]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [], "{operand}");
            let cleared = src.replace("\n    assert!", "\n    xs.clear();\n    assert!");
            assert_eq!(hits(&cleared), [(5, "all-unguarded")], "{operand} then cleared");
        }
        for (binding, compared) in [
            ("let ids: Vec<&str> = xs.iter().map(|l| l.id()).collect();", "assert_eq!(ids, [\"a\", \"b\"]);"),
            ("let ids = xs.iter().cloned().collect::<Vec<_>>();", "assert_eq!([\"a\"], ids);"),
            ("let ids = xs.iter().copied().collect::<Vec<_>>();", "assert_eq!(ids, [1]);"),
            ("let ids: Vec<_> = xs.iter().copied().collect::<Vec<_>>().into_iter().collect();", "assert_eq!(ids, [1]);"),
        ] {
            let src = format!("#[test]\nfn t() {{\n    {binding}\n    {compared}\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&src), [], "{binding}");
            let filtered = src.replace(binding, &binding.replace(".iter()", ".iter().filter(|x| keep(x))"));
            assert_eq!(hits(&filtered), [(5, "all-unguarded")], "{binding} through a filter");
            let rebound = src.replace(&format!("    {compared}\n"), &format!("    let ids = other();\n    {compared}\n"));
            assert_eq!(hits(&rebound), [(6, "all-unguarded")], "{binding} then bound again");
            for change in ["ids = vec![1];", "ids.clear();", "reset(&mut ids);", "ids.push(1);"] {
                let reassigned =
                    src.replace("let ids", "let mut ids").replace(&format!("    {compared}\n"), &format!("    {change}\n    {compared}\n"));
                assert_eq!(hits(&reassigned), [(6, "all-unguarded")], "{binding} then {change}");
            }
            let cleared = src.replace("\n    assert!", "\n    xs.clear();\n    assert!");
            assert_eq!(hits(&cleared), [(6, "all-unguarded")], "{binding} then the source cleared");
        }
    }

    #[test]
    fn all_equality_guards_stop_at_other_collect_targets() {
        for operand in [
            "xs.iter().copied().collect().into_iter().collect::<Vec<_>>()",
            "xs.iter().copied().collect().into_iter().collect()",
            "xs.iter().copied().collect().clone()",
        ] {
            for compared in [format!("{operand}, [vec![]]"), format!("[vec![]], {operand}")] {
                let src = format!("#[test]\nfn t() {{\n    assert_eq!({compared});\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
                assert_eq!(hits(&src), [(4, "all-unguarded")], "{compared}");
            }
        }
        for binding in [
            "let ids: Option<Vec<u8>> = xs.iter().copied().collect();",
            "let ids: Result<Vec<u8>, E> = xs.iter().copied().collect();",
            "let ids: Items = xs.iter().copied().collect();",
            "let ids = xs.iter().copied().collect();",
            "let ids: Vec<_> = xs.iter().copied().collect().into_iter().collect();",
            "let ids: Vec<_> = xs.iter().copied().collect().into_iter().collect::<Vec<_>>();",
            "let ids: Vec<_> = xs.iter().copied().collect().clone();",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    {binding}\n    assert_eq!(ids.into_iter().collect::<Vec<_>>(), [vec![]]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n"
            );
            assert_eq!(hits(&src), [(5, "all-unguarded")], "{binding}");
        }
        for target in ["Option<Vec<_>>", "Result<Vec<_>, E>", "Items"] {
            let operand = format!("xs.iter().copied().collect::<{target}>().iter().collect::<Vec<_>>()");
            let direct = format!("#[test]\nfn t() {{\n    assert_eq!({operand}, [vec![]]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n");
            assert_eq!(hits(&direct), [(4, "all-unguarded")], "{target} compared directly");
            let derived = format!(
                "#[test]\nfn t() {{\n    let ids = {operand};\n    assert_eq!(ids, [vec![]]);\n    assert!(xs.iter().all(|x| valid(x)));\n}}\n"
            );
            assert_eq!(hits(&derived), [(5, "all-unguarded")], "{target} through a local");
        }
    }

    #[test]
    fn all_skips_const_and_static_arrays_of_the_file() {
        let test = "#[test]\nfn t() {\n    assert!(NAMES.iter().all(|n| valid(n)));\n}\n";
        for decl in [
            "const NAMES: [&str; 2] = [\"a\", \"b\"];\n",
            "static NAMES: [u8; N] = [0; N];\nconst N: usize = 4;\n",
            "pub(crate) static mut NAMES: [u8; 1] = [0];\n",
        ] {
            let src = format!("{decl}{test}");
            assert_eq!(hits(&src), [], "{decl}");
        }
        for decl in ["const NAMES: [&str; 0] = [];\n", "const NAMES: &[&str] = &[\"a\"];\n", "fn my_const() {}\nlet NAMES: [u8; 2] = f();\n", ""] {
            let src = format!("{decl}{test}");
            let line = src.lines().position(|l| l.contains("assert!")).map_or(0, |p| p + 1);
            assert_eq!(hits(&src), [(line, "all-unguarded")], "{decl}");
        }
        let shadowed = "const NAMES: [&str; 2] = [\"a\", \"b\"];\n#[test]\nfn t() {\n    let NAMES = items();\n    assert!(NAMES.iter().all(|n| valid(n)));\n}\n";
        assert_eq!(hits(shadowed), [(5, "all-unguarded")], "a local of the same name");
        for (other_type, other_value, found) in [("[u8; 0]", "[]", true), ("&[u8]", "&[]", true), ("[u8; 3]", "[0; 3]", false)] {
            for (first_type, first_value, second_type, second_value) in
                [("[u8; 2]", "[0; 2]", other_type, other_value), (other_type, other_value, "[u8; 2]", "[0; 2]")]
            {
                let src = format!(
                    "mod a {{ const CASES: {first_type} = {first_value}; }}\nmod b {{\nconst CASES: {second_type} = {second_value};\n#[test]\nfn t() {{\n    assert!(CASES.iter().all(|n| valid(n)));\n}}\n}}\n"
                );
                let want: &[(usize, &str)] = if found { &[(6, "all-unguarded")] } else { &[] };
                assert_eq!(hits(&src), want, "{first_type} and {second_type}");
            }
        }
    }

    #[test]
    fn all_windows_need_as_many_items_as_their_size() {
        for (array, method, found) in [
            ("[a, b, c, d]", "windows(2)", false),
            ("[a, b]", "windows(2)", false),
            ("[a]", "windows(2)", true),
            ("[a, b]", "windows(k)", true),
            ("[a]", "chunks(3)", false),
            ("[a, b]", "chunks_exact(3)", true),
            ("[a, b, c]", "chunks_exact(3)", false),
        ] {
            let src =
                format!("#[test]\nfn t() {{\n    let xs = {array}.map(|s| node(s));\n    assert!(xs.{method}.all(|w| w[0].y == w[1].y));\n}}\n");
            let want: &[(usize, &str)] = if found { &[(4, "all-unguarded")] } else { &[] };
            assert_eq!(hits(&src), want, "{array}.{method}");
        }
    }

    #[test]
    fn all_guards_accept_asserted_locals_that_count() {
        let src = "#[test]\nfn t() {\n    let row = cards.iter().filter(|c| first_row(c)).count();\n    assert_eq!(row, 4, \"four cards\");\n    assert!(cards.iter().all(|c| c.x < 10));\n}\n";
        assert_eq!(hits(src), []);
        let summed = src.replace(".count()", ".map(|c| c.w).sum::<u32>()");
        assert_eq!(hits(&summed), [(5, "all-unguarded")], "a sum does not count items");
        let message = src.replace("assert_eq!(row, 4, \"four cards\")", "assert_eq!(a, b, \"{}\", row)");
        assert_eq!(hits(&message), [(5, "all-unguarded")], "a count in a failure message checks nothing");
        let unused = src.replace("    assert_eq!(row, 4, \"four cards\");\n", "");
        assert_eq!(hits(&unused), [(4, "all-unguarded")], "a count no assertion reads checks nothing");
        for change in ["let row = 4;", "row = 4;", "reset(&mut row);"] {
            let changed = src.replace("    assert_eq!(row", &format!("    {change}\n    assert_eq!(row"));
            assert_eq!(hits(&changed), [(6, "all-unguarded")], "{change} before the assertion");
        }
        let later = src.replace("    assert_eq!(row, 4, \"four cards\");\n", "    assert_eq!(row, 4);\n    let row = 4;\n");
        assert_eq!(hits(&later), [], "the count reaches the assertion before it is bound again");
    }

    #[test]
    fn all_respects_condition_polarity() {
        for condition in [
            "!xs.iter().all(|x| *x > 0)",
            "!(xs.iter().all(|x| *x > 0))",
            "ready() && !xs.iter().all(|x| *x > 0)",
            "!xs.iter().all(|x| *x > 0) && ready()",
            "xs.iter().all(|x| *x > 0) == false",
            "ready() && (xs.iter().all(|x| *x > 0) == false)",
            "false == xs.iter().all(|x| *x > 0)",
        ] {
            let good = format!("#[test]\nfn t() {{\n    assert!({condition});\n}}\n");
            assert_eq!(hits(&good), [], "{condition}");
            let bad = format!("#[test]\nfn t() {{\n    assert!(({condition}) && ys.iter().all(|y| *y > 0));\n}}\n");
            assert_eq!(hits(&bad), [(3, "all-unguarded")], "a positive operand beside {condition}");
        }
    }

    #[test]
    fn all_reports_positive_boolean_operands() {
        for condition in [
            "xs.iter().all(|x| *x > 0)",
            "ready() && xs.iter().all(|x| *x > 0)",
            "xs.iter().all(|x| *x > 0) && ready()",
            "ready() || xs.iter().all(|x| *x > 0)",
            "xs.iter().all(|x| *x > 0) || ready()",
            "!!xs.iter().all(|x| *x > 0)",
            "!xs.iter().all(|x| *x > 0) == false",
            "!(xs.iter().all(|x| *x > 0) == false)",
        ] {
            let bad = format!("#[test]\nfn t() {{\n    assert!({condition});\n}}\n");
            assert_eq!(hits(&bad), [(3, "all-unguarded")], "{condition}");
            let good = bad.replace("    assert!", "    assert_eq!(xs.len(), 3);\n    assert!");
            assert_eq!(hits(&good), [], "a length check guards {condition}");
        }
    }

    #[test]
    fn all_guards_use_assertion_operands_and_skip_messages() {
        for name in ["assert", "debug_assert", "prop_assert"] {
            let good = format!("#[test]\nfn t() {{\n    {name}!(xs.len() > 0);\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&good), [], "{name} condition");
            let bad = format!("#[test]\nfn t() {{\n    {name}!(ready(), \"length {{}}\", xs.len());\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&bad), [(4, "all-unguarded")], "{name} message");
        }
        for name in ["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne", "prop_assert_eq", "prop_assert_ne"] {
            for (left, right) in [("xs.len()", "3"), ("3", "xs.len()")] {
                let good = format!("#[test]\nfn t() {{\n    {name}!({left}, {right});\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
                assert_eq!(hits(&good), [], "{name} operands");
            }
            let bad = format!("#[test]\nfn t() {{\n    {name}!(a, b, \"length {{}}\", xs.len());\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&bad), [(4, "all-unguarded")], "{name} message");
        }
    }

    #[test]
    fn all_guards_require_checks_of_collection_properties() {
        for expr in ["xs.len()", "xs.is_empty()", "xs.iter().count()", "xs.first()", "xs.iter().any(|x| *x > 0)", "xs.iter().next()", "xs.last()"] {
            let bad = format!("#[test]\nfn t() {{\n    let _ = {expr};\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&bad), [(4, "all-unguarded")], "unused {expr}");
            let good = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, expected);\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&good), [], "checked {expr}");
        }
    }

    #[test]
    fn all_guards_accept_first_item_access_that_fails_when_empty() {
        for expr in [
            "xs[0]",
            "xs[1]",
            "xs[12]",
            "xs.first().unwrap()",
            "xs.first().expect(\"item\")",
            "xs.iter().next().unwrap()",
            "xs.iter().next().expect(\"item\")",
        ] {
            let good = format!("#[test]\nfn t() {{\n    let _ = {expr};\n    assert!(xs.iter().all(|x| *x > 0));\n}}\n");
            assert_eq!(hits(&good), [], "{expr} fails when empty");
            let inner = format!("#[test]\nfn t() {{\n    assert!(xs.iter().all(|x| {expr} > 0));\n}}\n");
            assert_eq!(hits(&inner), [(3, "all-unguarded")], "{expr} inside the predicate");
            let message = format!("#[test]\nfn t() {{\n    assert!(xs.iter().all(|x| *x > 0), \"item {{:?}}\", {expr});\n}}\n");
            assert_eq!(hits(&message), [(3, "all-unguarded")], "{expr} inside the message");
        }
        let literal = "#[test]\nfn t() {\n    let _ = [0];\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(literal), [(4, "all-unguarded")], "an array literal does not access an item");
        let other = literal.replace("[0]", "[3]");
        assert_eq!(hits(&other), [(4, "all-unguarded")], "an array literal of another number does not access an item");
        let range = "#[test]\nfn t() {\n    let _ = &xs[1..];\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(range), [(4, "all-unguarded")], "a slice range is not an item access");
        let item = "#[test]\nfn t() {\n    assert!(rows()[0].iter().all(|r| r.ok));\n}\n";
        assert_eq!(hits(item), [(3, "all-unguarded")], "indexing the collection `.all` reads checks only the outer one");
        for view in ["iter_mut()", "windows(2)", "chunks(2)"] {
            let inner = item.replace("iter()", view);
            assert_eq!(hits(&inner), [(3, "all-unguarded")], "an item read through {view}");
        }
        let summed = "#[test]\nfn t() {\n    let sum: u8 = rows[0].iter().sum();\n    assert_eq!(sum, 6);\n    assert!(rows.iter().all(|r| r.len() == 3));\n}\n";
        assert_eq!(hits(summed), [], "an item iterated for another call still shows that the outer collection has items");
    }

    #[test]
    fn all_guards_accept_panicking_first_item_bindings() {
        let good = "#[test]\nfn t() {\n    let Some(x) = xs.first() else { panic!(\"empty\") };\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(good), []);
        let bad = "#[test]\nfn t() {\n    let Some(x) = xs.first() else { skip(); };\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(bad), [(4, "all-unguarded")]);
    }

    #[test]
    fn a_first_callback_call_guards_the_callback_collection() {
        let src = "#[test]\nfn t() {\n    let callbacks = callbacks();\n    callbacks[0]();\n    assert!(callbacks.iter().all(|f| f() > 0));\n}\n";
        assert_eq!(only("all-unguarded", src), []);
    }

    #[test]
    fn all_hits_count_changes_anywhere_in_their_test() {
        let src = "#[should_panic]\n#[test]\nfn t() {\n    let xs = f();\n    assert!(xs.iter().all(|x| *x > 0));\n}\nfn other() {}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 5);
        let guarded = src.replace("    assert!(xs.iter()", "    assert!(!xs.is_empty());\n    assert!(xs.iter()");
        assert_eq!(hits(&guarded), [], "the guard prevents the finding before deletion");
        for line in [1, 2, 3, 4, 5, 6] {
            assert!(touches(&found[0], Some(&[line].into_iter().collect())), "test line {line}");
        }
        assert!(!touches(&found[0], Some(&[7].into_iter().collect())), "another function is outside the test");
        let diff = "diff --git a/crates/x/src/tests.rs b/crates/x/src/tests.rs\n--- a/crates/x/src/tests.rs\n+++ b/crates/x/src/tests.rs\n@@ -5 +4,0 @@\n-    assert!(!xs.is_empty());\n";
        let changed = parse_diff(diff, &|_, _| false);
        assert!(touches(&found[0], changed["crates/x/src/tests.rs"].as_ref()), "removing a guard changes the test");
    }

    #[test]
    fn all_allow_comments_stay_near_the_finding() {
        let distant = "#[test]\nfn t() {\n    // test-lint: allow all-unguarded empty input is allowed\n    let xs = f();\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(distant), [(5, "all-unguarded")]);
        let adjacent = "#[test]\nfn t() {\n    let xs = f();\n    // test-lint: allow all-unguarded empty input is allowed\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(adjacent), []);
        let same = "#[test]\nfn t() {\n    assert!(xs.iter().all(|x| *x > 0)); // test-lint: allow all-unguarded empty input is allowed\n}\n";
        assert_eq!(hits(same), []);
    }

    #[test]
    fn only_weak_checks_are_reported_once_per_test() {
        let bad = "#[test]\nfn t() {\n    assert!(parse(\"a\").is_ok());\n    assert!(!list().is_empty());\n}\n";
        assert_eq!(hits(bad), [(2, "only-weak")]);
        let good = "#[test]\nfn t() {\n    assert!(parse(\"a\").is_ok());\n    assert_eq!(parse(\"a\").unwrap(), 1);\n}\n";
        assert_eq!(hits(good), []);
        let refusal = "#[test]\nfn t() {\n    assert!(parse(\"\").is_err());\n}\n";
        assert_eq!(hits(refusal), [], "is_err is not on the plan's list");
        let compound = "#[test]\nfn t() {\n    assert!(a.is_some() && a == Some(2));\n}\n";
        assert_eq!(hits(compound), []);
        for cond in ["(parse(\"x\").is_ok())", "((parse(\"x\").is_ok()))", "!(list().is_empty())", "(!list().is_empty())"] {
            let src = format!("#[test]\nfn t() {{\n    assert!({cond});\n}}\n");
            assert_eq!(hits(&src), [(2, "only-weak")], "{cond}");
        }
        let grouped = "#[test]\nfn t() {\n    assert!((a.is_some()) && (a == Some(2)));\n}\n";
        assert_eq!(hits(grouped), [], "parentheses around one side of a comparison stay");
    }

    #[test]
    fn functions_declared_in_a_test_count_only_when_called() {
        let unused = "#[test]\nfn t() {\n    fn unused() {\n        assert_eq!(1, 1);\n    }\n    assert!(parse(\"x\").is_ok());\n}\n";
        assert_eq!(hits(unused), [(2, "only-weak")], "a declared function's assertion does not run");
        let array_return =
            unused.replace("fn unused() {\n        assert_eq!(1, 1);", "fn unused() -> [u8; 1] {\n        assert_eq!(1, 1);\n        [1]");
        assert_eq!(hits(&array_return), [(2, "only-weak")], "a declared function with an array return type");
        let macro_only = "#[test]\nfn t() {\n    macro_rules! check {\n        () => { assert_eq!(1, 1) };\n    }\n    f();\n}\n";
        assert_eq!(hits(macro_only), [(2, "no-assertion")], "a declared macro's assertion does not run");
        for dropped in [
            "let _ = async { assert_eq!(f(), 1); };",
            "let _ = async move { assert_eq!(f(), 1); };",
            "let _ = || assert_eq!(f(), 1);",
            "let _ = move |x| assert_eq!(x, 1);",
            "let _ = async || { assert_eq!(compute(), 1); };",
            "let _ = async move |x| { assert_eq!(x, 1); };",
            "let _future = async { assert_eq!(f(), 1); };",
            "let _ = async || assert_eq!(f(), 1);",
            "let _ = async move |x| assert_eq!(x, 1);",
            "let _ = (|| { assert_eq!(f(), 1); });",
            "let _ = ((async { assert_eq!(f(), 1); }));",
        ] {
            let src = format!("#[test]\nfn t() {{\n    {dropped}\n}}\n");
            assert_eq!(hits(&src), [(2, "no-assertion")], "{dropped}");
        }
        let kept = "#[test]\nfn t() {\n    let check = || assert_eq!(f(), 1);\n    check();\n}\n";
        assert_eq!(hits(kept), [], "a named closure can be called");
        assert_eq!(hits(&kept.replace("    check();\n", "")), [(2, "no-assertion")], "a named closure that is never called");
        assert_eq!(hits(&kept.replace("    check();\n", "    run(check);\n")), [], "a named closure passed on can be called");
        let awaited = "#[test]\nfn t() {\n    let _ = async { assert_eq!(f(), 1); }.await;\n}\n";
        assert_eq!(hits(awaited), [], "an awaited block runs");
        let invoked = "#[test]\nfn t() {\n    let _ = (|| { assert_eq!(f(), 1); })();\n}\n";
        assert_eq!(hits(invoked), [], "a grouped closure that is called runs");
        let conditional = "#[test]\nfn t() {\n    if let _ = || () {\n        assert_eq!(f(), 1);\n    };\n}\n";
        assert_eq!(hits(conditional), [], "an `if let` pattern is not a statement");
        let called = unused.replace("    assert!(parse", "    unused();\n    assert!(parse");
        let files = [("crates/x/src/tests.rs".to_owned(), called.clone())];
        let with_helpers = Ctx { helpers: asserting_helpers(&files), ..ctx() };
        assert_eq!(hits_in("crates/x/src/tests.rs", &called, &with_helpers), [], "a call to it checks");
    }

    #[test]
    fn should_panic_counts_only_when_applied() {
        let weak = "#[test]\nfn t() {\n    assert!(parse(\"x\").is_ok());\n}\n";
        for attr in [
            "#[should_panic]",
            "#[ should_panic(expected = \"x\") ]",
            "#[cfg_attr(test, should_panic)]",
            "#[cfg_attr( test , should_panic(expected = \"x\"))]",
        ] {
            assert_eq!(hits(&format!("{attr}\n{weak}")), [], "{attr}");
        }
        for attr in ["#[cfg_attr(any(), should_panic)]", "#[cfg_attr(windows, should_panic)]", "#[doc = \"should_panic\"]", "#[allow(should_panic)]"]
        {
            assert_eq!(hits(&format!("{attr}\n{weak}")), [(3, "only-weak")], "{attr}");
        }
    }

    #[test]
    fn self_compare_needs_the_same_plain_expression() {
        let bad = "#[test]\nfn t() {\n    let x = f();\n    assert_eq!(x.len(), x.len());\n    assert_eq!(&x, x);\n}\n";
        assert_eq!(hits(bad), [(4, "self-compare"), (5, "self-compare")]);
        let good = "#[test]\nfn t() {\n    assert_eq!(write(&doc), write(&doc), \"deterministic\");\n    assert_eq!(f(\"a\"), f(\"b\"));\n    assert_ne!(\"a b\", \"ab\");\n    assert_ne!(x /* one */, x.y);\n    assert_ne!(' ', ':');\n}\n";
        assert_eq!(hits(good), [], "literal text, including its spaces, is compared");
    }

    #[test]
    fn self_compare_counts_changes_through_the_second_operand() {
        let src = "#[test]\nfn t() {\n    assert_eq!(\n        actual,\n        actual,\n        \"comparison\"\n    );\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        assert_eq!(hit.rule, Rule::SelfCompare);
        assert_eq!((hit.line, hit.first, hit.last), (3, 3, 5));
        for line in [3, 4, 5] {
            assert!(touches(hit, Some(&[line].into_iter().collect())), "changed line {line}");
        }
        for line in [2, 6, 7] {
            assert!(!touches(hit, Some(&[line].into_iter().collect())), "changed line {line}");
        }
        assert_eq!(hits(&src.replacen("        actual,", "        expected,", 1)), []);
    }

    #[test]
    fn self_compare_keeps_exemptions_near_the_macro_opening() {
        let src = "#[test]\nfn t() {\n    assert_eq!( // MARKER\n        actual, // OPERAND\n        actual\n    );\n}\n";
        let allow = "test-lint: allow self-compare checks the lint";
        assert_eq!(hits(&src.replace("MARKER", allow)), []);
        assert_eq!(hits(&src.replace("    assert_eq!", &format!("    // {allow}\n    assert_eq!"))), []);
        assert_eq!(hits(&src.replace("OPERAND", allow)), [(3, "self-compare")]);
    }

    #[test]
    fn a_process_test_must_read_its_output() {
        let bad = "#[test]\nfn t() {\n    let out = Command::new(bin()).arg(\"x\").output().unwrap();\n    assert!(out.status.success());\n}\n";
        assert_eq!(hits(bad), [(2, "exit-status-only")]);
        let good = "#[test]\nfn t() {\n    let out = Command::new(bin()).output().unwrap();\n    assert!(out.status.success());\n    assert_eq!(out.stdout, b\"ok\\n\");\n}\n";
        assert_eq!(hits(good), []);
    }

    #[test]
    fn process_status_checks_require_every_boolean_operand_to_check_status() {
        let good = "#[test]\nfn t() {\n    let status = Command::new(\"cp\").arg(src).arg(&destination).status().unwrap();\n    assert!(status.success() && destination.exists());\n}\n";
        assert_eq!(hits(good), []);
        let borrowed = good.replace("status.success() && destination.exists()", "status.success() && &actual == &expected");
        assert_eq!(hits(&borrowed), []);
        for condition in [
            "status.success() && status.code() == Some(0)",
            "status.success()",
            "status.success() || destination.exists()",
            "status.success() && (status.code() == Some(0) || destination.exists())",
        ] {
            let bad = good.replace("status.success() && destination.exists()", condition);
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{condition}");
        }
        let grouped =
            good.replace("status.success() && destination.exists()", "status.success() && (destination.exists() && status.code() == Some(0))");
        assert_eq!(hits(&grouped), [], "a grouped conjunction that checks the destination");
    }

    #[test]
    fn process_status_checks_judge_parenthesized_operands_by_their_own_operands() {
        let good = "#[test]\nfn t() {\n    let status = Command::new(\"cp\").arg(src).arg(&destination).status().unwrap();\n    assert!(status.success() && (status.success() && destination.exists()));\n}\n";
        assert_eq!(hits(good), []);
        let alternative = good.replace("(status.success() && destination.exists())", "(status.success() || destination.exists())");
        assert_eq!(hits(&alternative), [(2, "exit-status-only")]);
    }

    #[test]
    fn process_status_checks_accept_every_comparison_assertion() {
        for name in ["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne", "prop_assert_eq", "prop_assert_ne"] {
            let bad = format!(
                "#[test]\nfn t() {{\n    let out = Command::new(bin()).output().unwrap();\n    {name}!(out.status.code(), Some(0), \"{{:?}}\", out.stderr);\n}}\n"
            );
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{name}");
            let good = bad.replace("Some(0)", "parse_code(&out.stdout)");
            assert_eq!(hits(&good), [], "{name} reads output in its second operand");
        }
    }

    #[test]
    fn process_status_checks_accept_either_compared_operand() {
        for name in ["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne", "prop_assert_eq", "prop_assert_ne"] {
            for (expected, status) in [("Some(0)", "out.status.code()"), ("true", "out.status.success()")] {
                let bad = format!(
                    "#[test]\nfn t() {{\n    let out = Command::new(bin()).output().unwrap();\n    {name}!({expected}, {status}, \"{{:?}}\", out.stdout);\n}}\n"
                );
                assert_eq!(hits(&bad), [(2, "exit-status-only")], "{name} with {status} on the right");
                let good = bad.replace(expected, "parse_status(&out.stderr)");
                assert_eq!(hits(&good), [], "{name} reads output in its first operand");
                let message = bad.replace(status, "expected_status");
                assert_eq!(hits(&message), [], "{name} has no status check in its operands");
            }
        }
    }

    #[test]
    fn process_output_in_failure_messages_does_not_count_as_reading() {
        for assertion in ["assert!(out.status.success()", "debug_assert!(out.status.success()", "prop_assert!(out.status.success()"] {
            let bad =
                format!("#[test]\nfn t() {{\n    let out = Command::new(bin()).output().unwrap();\n    {assertion}, \"{{:?}}\", out.stderr);\n}}\n");
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{assertion}");
            let good = bad.replace("out.status.success()", "out.status.success() && out.stdout == expected");
            assert_eq!(hits(&good), [], "output in the condition of {assertion}");
        }
        for assertion in ["assert_eq", "assert_ne"] {
            let bad = format!(
                "#[test]\nfn t() {{\n    let out = Command::new(bin()).output().unwrap();\n    {assertion}!(out.status.code(), f::<A, B>(), \"{{:?}}\", out.stderr);\n}}\n"
            );
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{assertion}");
            let good = bad.replace("f::<A, B>()", "from_slice(&out.stdout)");
            assert_eq!(hits(&good), [], "output in the second operand of {assertion}");
        }
    }

    #[test]
    fn stream_configuration_does_not_count_as_reading_output() {
        for stream in ["stdout", "stderr", "stdin"] {
            let bad = format!(
                "#[test]\nfn t() {{\n    let out = Command::new(bin()).{stream}(Stdio::piped()).output().unwrap();\n    assert!(out.status.success());\n}}\n"
            );
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{stream} configuration");
            let good = bad.replace("    assert!", "    let _ = out.stderr;\n    assert!");
            assert_eq!(hits(&good), [], "reading a field after {stream} configuration");
        }
        let bad = "#[test]\nfn t() {\n    let out = Command::new(bin()).stdout (std::process::Stdio::piped()).output().unwrap();\n    assert!(out.status.success());\n}\n";
        assert_eq!(hits(bad), [(2, "exit-status-only")]);
        let good = bad.replace("std::process::Stdio::piped()", "output.stdout");
        assert_eq!(hits(&good), [], "a field read in a builder argument counts");
    }

    #[test]
    fn output_inspection_counts_outside_failure_messages() {
        for read in [
            "out.stdout",
            "out.stderr",
            "String::from_utf8(out.stdout)",
            "fs::read(path)",
            "read_to_string(path)",
            "from_slice(data)",
            "from_str(text)",
            "text.contains(needle)",
        ] {
            let bad = format!(
                "#[test]\nfn t() {{\n    let out = Command::new(bin()).output().unwrap();\n    assert!(out.status.success(), \"{{:?}}\", {read});\n}}\n"
            );
            assert_eq!(hits(&bad), [(2, "exit-status-only")], "{read} in a message");
            let good = bad.replace("    assert!", &format!("    let _ = {read};\n    assert!"));
            assert_eq!(hits(&good), [], "{read} outside a message");
        }
    }

    #[test]
    fn failure_messages_are_removed_for_every_standard_assertion() {
        for name in [
            "assert",
            "debug_assert",
            "prop_assert",
            "assert_eq",
            "assert_ne",
            "debug_assert_eq",
            "debug_assert_ne",
            "prop_assert_eq",
            "prop_assert_ne",
        ] {
            let operands = if guard_arg_count(name) == 1 { "true" } else { "left, right" };
            let bad = format!("#[test]\nfn t() {{\n    assert!(xs.iter().all(|x| *x > 0));\n    {name}!({operands}, \"{{:?}}\", xs[0]);\n}}\n");
            assert_eq!(hits(&bad), [(3, "all-unguarded")], "{name} message");
            let good = bad.replace("    assert!", "    let _ = xs[0];\n    assert!");
            assert_eq!(hits(&good), [], "access outside the {name} message");
        }
    }

    #[test]
    fn assertion_arguments_keep_turbofish_groups_and_split_comparisons() {
        for operand in ["f::<A, B>()", "f::<A, Vec<B, C>>()", "f :: <A, B>()", "<P as Trait<A, B>>::VALUE", "&<P as Trait<A, B>>::get()"] {
            let src = format!("{operand}, expected, message");
            let m = mask(&src);
            let args: Vec<&str> = split_args(&m, 0, m.len()).into_iter().map(|(from, to)| src[from..to].trim()).collect();
            assert_eq!(args, [operand, "expected", "message"], "{operand}");
            let comparison = format!("a < b, {operand} > c, message");
            let m = mask(&comparison);
            let args: Vec<&str> = split_args(&m, 0, m.len()).into_iter().map(|(from, to)| comparison[from..to].trim()).collect();
            assert_eq!(args, ["a < b", &format!("{operand} > c"), "message"], "comparisons around {operand}");
        }
        let shift = "a << b, c";
        let m = mask(shift);
        assert_eq!(split_args(&m, 0, m.len()).len(), 2, "a shift opens no generic arguments");
        let qualified = "#[test]\nfn t() {\n    assert_eq!(<Pair as Trait<u8, u16>>::VALUE, read_value());\n}\n";
        assert_eq!(only("constant-echo", qualified), [], "the second operand is a computed value, not a message");
    }

    #[test]
    fn a_test_needs_an_assertion_or_an_asserting_helper() {
        let bad = "#[test]\nfn t() {\n    let d = open(\"x\").unwrap();\n    d.save();\n}\n";
        assert_eq!(hits(bad), [(2, "no-assertion")]);
        let panics = "fn f() {}\n/// Panics.\n#[should_panic(expected = \"x\")]\n#[test]\nfn p() {\n    f();\n}\n";
        assert_eq!(hits(panics), [], "#[should_panic] before #[test]");
        let src = "fn same(a: u8, b: u8) {\n    assert_eq!(a, b);\n}\nfn twice(a: u8) {\n    same(a, a);\n}\n#[test]\nfn t() {\n    twice(f());\n}\n#[test]\n#[should_panic]\nfn p() {\n    f();\n}\n#[test]\nfn q() {\n    check_round_trip(f());\n}\n";
        let helpers = asserting_helpers(&[("crates/x/tests/it.rs".to_owned(), src.to_owned())]);
        assert!(helpers["crates/x"].contains("twice"), "{helpers:?}");
        let ctx = Ctx { helpers, ..Ctx::default() };
        assert_eq!(hits_in("crates/x/tests/it.rs", src, &ctx), []);
        assert_eq!(hits_in("crates/y/tests/it.rs", src, &ctx), [(8, "no-assertion")], "another crate's helper does not count");
        let kit = asserting_helpers(&[("crates/testkit/src/lib.rs".to_owned(), src.to_owned()), ("crates/y/src/lib.rs".to_owned(), String::new())]);
        assert!(kit["crates/y"].contains("twice"), "testkit helpers count in every crate: {kit:?}");
        assert_eq!(hits_in("crates/x/tests/it.rs", src, &Ctx::default()), [(8, "no-assertion")]);
    }

    #[test]
    fn generic_asserting_calls_count_for_functions_and_methods() {
        for call in ["check_round_trip::<u8>()", "check_round_trip::<A, Vec<B>>(x)", "value.check::<T>()", "value.check :: <Vec<Vec<T>>> ()"] {
            let src = format!("#[test]\nfn t() {{\n    {call};\n}}\n");
            assert_eq!(hits(&src), [], "{call}");
        }
        for expression in ["check_round_trip::<u8>", "value.check::<T>", "round_trip::<u8>()", "value.round_trip::<T>()"] {
            let src = format!("#[test]\nfn t() {{\n    let _ = {expression};\n}}\n");
            assert_eq!(hits(&src), [(2, "no-assertion")], "{expression}");
        }
    }

    #[test]
    fn generic_crate_helpers_count_through_other_helpers() {
        let defs = "fn same<T>(a: T, b: T) { assert_eq!(a, b); }\nfn twice<T>(a: T) { same::<T>(a, a); }\nfn idle<T>() {}\n";
        let helpers = asserting_helpers(&[("crates/x/tests/helpers.rs".to_owned(), defs.to_owned())]);
        assert!(helpers["crates/x"].contains("same"));
        assert!(helpers["crates/x"].contains("twice"));
        assert!(!helpers["crates/x"].contains("idle"));
        let ctx = Ctx { helpers, ..Ctx::default() };
        for call in ["same::<u8>(a, b)", "twice::<Vec<Vec<u8>>>(x)"] {
            let src = format!("#[test]\nfn t() {{\n    {call};\n}}\n");
            assert_eq!(hits_in("crates/x/tests/it.rs", &src, &ctx), [], "{call}");
            assert_eq!(hits_in("crates/y/tests/it.rs", &src, &ctx), [(2, "no-assertion")], "{call} in another crate");
        }
        for expression in ["idle::<u8>()", "same::<u8>", "value.same::<u8>()"] {
            let src = format!("#[test]\nfn t() {{\n    let _ = {expression};\n}}\n");
            assert_eq!(hits_in("crates/x/tests/it.rs", &src, &ctx), [(2, "no-assertion")], "{expression}");
        }
    }

    #[test]
    fn early_returns_on_values_are_reported_and_resource_skips_are_not() {
        let bad = "#[test]\nfn t() {\n    let Some(n) = find() else { return };\n    assert_eq!(n, 2);\n}\n";
        assert_eq!(hits(bad), [(3, "early-return")]);
        let fonts = "#[test]\nfn t() {\n    let Some(face) = installed_family(\"Kufi\") else { return; };\n    assert_eq!(face.n, 2);\n}\n";
        assert_eq!(hits(fonts), []);
        let closure = "#[test]\nfn t() {\n    let f = |x: u8| { if x == 0 { return; } g(x) };\n    assert_eq!(f(1), ());\n}\n";
        assert_eq!(hits(closure), []);
        let last = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n    if g() { return; }\n}\n";
        assert_eq!(hits(last), []);
        let value = "#[test]\nfn t() -> Result<(), String> {\n    if f()? == 0 { return Ok(()); }\n    assert_eq!(g(), 1);\n    Ok(())\n}\n";
        assert_eq!(hits(value), [(3, "early-return")]);
        let checked = "#[test]\nfn t() {\n    for _ in 0..9 {\n        if g() == 1 {\n            assert_eq!(f(), 2);\n            return;\n        }\n    }\n    panic!(\"never stable\");\n}\n";
        assert_eq!(hits(checked), [], "a return after an assertion in its block");
        let said = "#[test]\nfn t() {\n    if !link(\"a\") {\n        eprintln!(\"skipped: no links here\");\n        return;\n    }\n    assert_eq!(f(), 2);\n}\n";
        assert_eq!(hits(said), [], "a return after a printed skip note");
        let commented = "#[test]\nfn t() {\n    let Some(w) = width() else { return }; // no wide font here\n    assert_eq!(w, 2);\n}\n";
        assert_eq!(hits(commented), [], "a return whose line says why");
        let quiet = "#[test]\nfn t() {\n    if !link(\"a\") {\n        return;\n    }\n    assert_eq!(f(), 2);\n}\n";
        assert_eq!(hits(quiet), [(4, "early-return")]);
    }

    #[test]
    fn ignore_needs_a_reason() {
        let bad = "#[test]\n#[ignore]\nfn t() {\n    assert_eq!(f(), 1);\n}\n#[ignore = \"  \"]\n#[test]\nfn u() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(bad), [(2, "ignore-without-reason"), (6, "ignore-without-reason")]);
        let good = "#[test]\n#[ignore = \"a benchmark: run with --ignored\"]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(good), []);
    }

    #[test]
    fn ignore_accepts_non_empty_raw_string_reasons() {
        for hashes in ["", "#", "##", "########"] {
            for reason in ["requires an external service", "  service  ", r"service \ path"] {
                let literal = format!("r{hashes}\"{reason}\"{hashes}");
                let src = format!("#[test]\n#[ignore = {literal}]\nfn t() {{ assert_eq!(f(), 1); }}\n");
                assert_eq!(hits(&src), [], "{literal}");
            }
            for reason in ["", "  ", "\t\n"] {
                let literal = format!("r{hashes}\"{reason}\"{hashes}");
                let src = format!("#[test]\n#[ignore = {literal}]\nfn t() {{ assert_eq!(f(), 1); }}\n");
                assert_eq!(hits(&src), [(2, "ignore-without-reason")], "{literal}");
            }
        }
    }

    #[test]
    fn env_gates_need_a_variable_ci_sets() {
        let bad = "#[test]\nfn t() {\n    let Ok(dir) = std::env::var(\"MY_SAMPLES\") else { return };\n    assert_eq!(count(&dir), 3);\n}\n";
        assert_eq!(hits(bad), [(3, "env-gate-unset")]);
        let ci = "#[test]\nfn t() {\n    if std::env::var(\"SET_IN_CI\").is_ok() { assert_eq!(f(), 1); }\n    assert_eq!(std::env::var(\"CARGO_PKG_NAME\").unwrap(), \"x\");\n}\n";
        assert_eq!(hits(ci), []);
        let child = "const CHILD: &str = \"X_TEST_CHILD\";\n#[test]\nfn t() {\n    if std::env::var_os(\"X_TEST_CHILD\").is_some() { assert_eq!(f(), 1); }\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(child), []);
    }

    #[test]
    fn env_gates_ignore_commented_out_setters() {
        for setter in ["cmd.env(\"MY_SAMPLES\", dir);", "std::env::set_var(\"MY_SAMPLES\", \"x\");", "const X: &str = \"MY_SAMPLES\";"] {
            for comment in [format!("// {setter}"), format!("/* {setter} */"), format!("/* outer /* {setter} */ end */")] {
                let src =
                    format!("{comment}\n#[test]\nfn t() {{\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(dir, expected);\n}}\n");
                assert_eq!(hits(&src), [(4, "env-gate-unset")], "{comment}");
            }
        }
    }

    #[test]
    fn env_gates_keep_code_setters_and_literal_contents() {
        for setter in [
            "cmd . env ( \"MY_SAMPLES\", dir);",
            "std::env::set_var ( \"MY_SAMPLES\", \"x\");",
            "set_var(\"MY_SAMPLES\", \"x\");",
            "use std::env::set_var; fn setup() { set_var(\"MY_SAMPLES\", \"x\"); }",
            "cmd.set_var(\"MY_SAMPLES\", \"x\");",
            "const X: &str = \"MY_SAMPLES\";",
            "cmd.env(/* name */ \"MY_SAMPLES\", dir);",
        ] {
            let src = format!("{setter}\n#[test]\nfn t() {{\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(dir, expected);\n}}\n");
            assert_eq!(hits(&src), [], "{setter}");
            assert_eq!(hits(&src.replacen("MY_SAMPLES", "OTHER_SAMPLES", 1)), [(4, "env-gate-unset")], "{setter}");
        }
        let src = "let a = \"https://host/*path*/\"; /* removed */ let b = r#\"// kept /* kept */\"#; // removed\nlet c = '/';";
        let masked = String::from_utf8(mask_parts(src, true, false)).unwrap();
        assert!(masked.contains("\"https://host/*path*/\""));
        assert!(masked.contains("r#\"// kept /* kept */\"#"));
        assert!(masked.contains("let c = '/';"));
        assert!(!masked.contains("removed"));
    }

    #[test]
    fn env_gates_require_setter_call_boundaries() {
        for reader in [
            "read_env(\"MY_SAMPLES\");",
            "cmd.read_env(\"MY_SAMPLES\");",
            "env(\"MY_SAMPLES\", dir);",
            "my_set_var(\"MY_SAMPLES\", \"x\");",
            "std::env::my_set_var(\"MY_SAMPLES\", \"x\");",
            "cmd.my_set_var(\"MY_SAMPLES\", \"x\");",
        ] {
            let src = format!("{reader}\n#[test]\nfn t() {{\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(dir, expected);\n}}\n");
            assert_eq!(hits(&src), [(4, "env-gate-unset")], "{reader}");
        }
    }

    #[test]
    fn sleep_in_test_code_is_reported() {
        let bad = "fn wait() {\n    std::thread::sleep(Duration::from_millis(5));\n}\n#[test]\nfn t() {\n    thread::sleep(D);\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(bad), [(2, "sleep"), (6, "sleep")]);
        let good = "fn sleep(d: D) {}\n#[test]\nfn t() {\n    run(\"$.sleep(250)\");\n    clock.sleep(D);\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(good), []);
        let shipped = "pub fn wait() {\n    std::thread::sleep(D);\n}\n#[cfg(test)]\nmod tests {}\n";
        assert_eq!(hits_in("crates/x/src/lib.rs", shipped, &ctx()), [], "code before #[cfg(test)] is not test code");
        assert_eq!(hits_in("xtask/src/test_lint.rs", shipped, &ctx()), [], "a name that only starts with test is not a test file");
        let after = "#[cfg(test)]\nmod tests {\n    fn w() { thread::sleep(D); }\n}\npub fn later() {\n    thread::sleep(D);\n}\n";
        assert_eq!(hits_in("crates/x/src/lib.rs", after, &ctx()), [(3, "sleep")], "code after a #[cfg(test)] module is not test code");
        for gate in ["all(test, windows)", "all( test , not(target_arch = \"wasm32\") )", "all(feature = \"x\", all(unix, test))"] {
            let gated = format!("#[cfg({gate})]\nmod tests {{\n    fn w() {{ thread::sleep(D); }}\n}}\n");
            assert_eq!(hits_in("crates/x/src/lib.rs", &gated, &ctx()), [(3, "sleep")], "{gate} holds only in tests");
        }
        for attr in ["#[ cfg(all(test, unix))]", "#[/* test-only */cfg(test)]", "# [cfg (test)]"] {
            let gated = format!("{attr}\nmod tests {{\n    fn w() {{ thread::sleep(D); }}\n}}\n");
            assert_eq!(hits_in("crates/x/src/lib.rs", &gated, &ctx()), [(3, "sleep")], "{attr}");
        }
        for gate in ["any(test, feature = \"x\")", "not(test)", "all(unix, not(test))", "feature = \"test\""] {
            let gated = format!("#[cfg({gate})]\nmod helpers {{\n    fn w() {{ thread::sleep(D); }}\n}}\n");
            assert_eq!(hits_in("crates/x/src/lib.rs", &gated, &ctx()), [], "{gate} also holds outside tests");
        }
        for test_file in [
            "crates/x/src/tests.rs",
            "crates/x/src/tests_wheel.rs",
            "crates/x/src/widget_tests.rs",
            "crates/x/tests/it/a.rs",
            "crates/testkit/src/lib.rs",
        ] {
            assert_eq!(hits_in(test_file, shipped, &ctx()), [(2, "sleep")], "{test_file}");
        }
    }

    fn wall_clock_lines(path: &str, src: &str) -> Vec<usize> {
        lint_file(path, src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).map(|h| h.line).collect()
    }

    #[test]
    fn clock_writes_from_passed_callbacks_are_reported() {
        for use_callback in [
            "invoke(&mut set);",
            "invoke(set);",
            "let alias = &mut set; invoke(alias);",
            "let alias = Some(set); invoke(alias.unwrap());",
            "let mut saved = Box::<&mut dyn FnMut()>::new(&mut set); saved();",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; let mut set = || {{ took = start.elapsed(); }}; {use_callback}\n    assert!(took < LIMIT);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), [4], "{use_callback}");
        }
        for use_callback in [
            "drop(set);",
            "{ let set = other; invoke(set); }",
            "consume(|set| { invoke(set); });",
            "for set in callbacks { invoke(set); }",
            "match other { Some(set) => invoke(set), _ => {} }",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; let mut set = || {{ took = start.elapsed(); }}; {use_callback}\n    assert!(took < LIMIT);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), Vec::<usize>::new(), "{use_callback}");
        }
    }

    #[test]
    fn stored_callbacks_do_not_write_clock_values() {
        for store in [
            "let _saved = Some(set);",
            "let saved = Some(set); drop(saved);",
            "let saved = Box::<&mut dyn FnMut()>::new(&mut set); drop(saved);",
            "let alias = &mut set;",
            "let _ = set;",
            "let _saved = (set,);",
            "let _saved = [set];",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {{ let mut set = || {{ took = start.elapsed(); }}; {store} }}\n    assert_eq!(took, Duration::ZERO);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), Vec::<usize>::new(), "{store}");
        }
    }

    #[test]
    fn array_repeat_callback_storage_does_not_write_clock_values() {
        for store in [
            "let saved = [set; 1]; drop(saved);",
            "let saved = [set; 0]; drop(saved);",
            "let saved = [(set); 1]; drop(saved);",
            "let saved = ([set; 0]); drop(saved);",
            "let saved = ([set; 1],); drop(saved);",
            "let saved = Some([set; 1]); drop(saved);",
            "let saved = Some([set; 0]); drop(saved);",
            "let saved = [[set; 1]; 1]; drop(saved);",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {{ let mut set = || {{ took = start.elapsed(); }}; {store} }}\n    assert_eq!(took, Duration::ZERO);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), Vec::<usize>::new(), "{store}");
        }
        for run in [
            "let mut saved = [set; 1]; saved[0]();",
            "let mut saved = [(set); 1]; saved[0]();",
            "let mut saved = Some([set; 1]); saved.as_mut().unwrap()[0]();",
            "let saved = [set(); 1]; drop(saved);",
            "let saved = [set(); 0]; drop(saved);",
            "let saved = [(set)(); 2]; drop(saved);",
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {{ let mut set = || {{ took = start.elapsed(); }}; {run} }}\n    assert_eq!(took, Duration::ZERO);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), [4], "{run}");
        }
    }

    #[test]
    fn callback_destructuring_keeps_unrelated_values_separate() {
        let src = "#[test]\nfn t() {\n    let mut took = Duration::ZERO; { let set = || { took = start.elapsed(); }; let (saved, other) = (set, || {}); other(); drop(saved); }\n    assert_eq!(took, Duration::ZERO);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), Vec::<usize>::new());
    }

    #[test]
    fn nested_tuple_callback_bindings_keep_unrelated_values_separate() {
        for (use_callback, expected) in [
            ("let ((mut saved,), other) = ((set,), || {}); saved(); drop(other);", vec![4_usize]),
            ("let (other, (mut saved,)) = (|| {}, (set,)); saved(); drop(other);", vec![4_usize]),
            ("let ((mut saved,), other) = ((set,), || {}); other(); drop(saved);", Vec::<usize>::new()),
            ("let (other, (mut saved,)) = (|| {}, (set,)); other(); drop(saved);", Vec::<usize>::new()),
        ] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {{ let set = || {{ took = start.elapsed(); }}; {use_callback} }}\n    assert!(took < LIMIT);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), expected, "{use_callback}");
        }
    }

    #[test]
    fn grouped_callback_discards_do_not_write_clock_values() {
        for discard in ["drop((set,));", "drop(Some(set));"] {
            let src = format!(
                "#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {{ let set = || {{ took = start.elapsed(); }}; {discard} }}\n    assert_eq!(took, Duration::ZERO);\n}}\n"
            );
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), Vec::<usize>::new(), "{discard}");
        }
    }

    #[test]
    fn clock_writes_in_unpolled_async_blocks_are_excluded() {
        let src = "#[test]\nfn t() {\n    let mut took = Duration::ZERO; { let _future = async { took = start.elapsed(); }; }\n    assert_eq!(took, Duration::ZERO);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), Vec::<usize>::new());
        let awaited = "#[tokio::test]\nasync fn t() {\n    let mut took = Duration::ZERO; async { took = start.elapsed(); }.await;\n    assert!(took < LIMIT);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", awaited), [4]);
        let named = "#[tokio::test]\nasync fn t() {\n    let mut took = Duration::ZERO; let future = async { took = start.elapsed(); }; future.await;\n    assert!(took < LIMIT);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", named), [4]);
        let moved = "#[tokio::test]\nasync fn t() {\n    let mut took = Duration::ZERO; async move { took = start.elapsed(); }.await;\n    assert_eq!(took, Duration::ZERO);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", moved), Vec::<usize>::new());
    }

    #[test]
    fn discarded_borrowing_async_blocks_do_not_write_clock_values() {
        for discard in [
            "drop(async { took = start.elapsed(); });",
            "std::mem::drop(async { took = start.elapsed(); });",
            "drop((async { took = start.elapsed(); }));",
            "drop((async { took = start.elapsed(); },));",
            "drop(Some(async { took = start.elapsed(); }));",
            "{ let future = async { took = start.elapsed(); }; drop(future); }",
            "let _ = async { took = start.elapsed(); };",
            "{ let _future = async { took = start.elapsed(); }; }",
            "async { took = start.elapsed(); };",
            "{ let (future, other) = (async { took = start.elapsed(); }, async {}); block_on(other); drop(future); }",
            "{ let ((future,), other) = ((async { took = start.elapsed(); },), async {}); block_on(other); drop(future); }",
            "{ let (other, (future,)) = (async {}, (async { took = start.elapsed(); },)); block_on(other); drop(future); }",
        ] {
            let src = format!("#[test]\nfn t() {{\n    let mut took = Duration::ZERO; {discard}\n    assert_eq!(took, Duration::ZERO);\n}}\n");
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), Vec::<usize>::new(), "{discard}");
        }
        for poll in [
            "async { took = start.elapsed(); }.await;",
            "(async { took = start.elapsed(); }).await;",
            "let future = async { took = start.elapsed(); }; future.await;",
            "{ let (future, other) = (async { took = start.elapsed(); }, async {}); future.await; drop(other); }",
            "{ let ((future,), other) = ((async { took = start.elapsed(); },), async {}); future.await; drop(other); }",
            "{ let (other, (future,)) = (async {}, (async { took = start.elapsed(); },)); future.await; drop(other); }",
        ] {
            let src = format!("#[tokio::test]\nasync fn t() {{\n    let mut took = Duration::ZERO; {poll}\n    assert!(took < LIMIT);\n}}\n");
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", &src), [4], "{poll}");
        }
    }

    #[test]
    fn clock_source_execution_edge_cases_keep_diagnostic_evidence() {
        let cases = [
            (
                "shadowed drop callback",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; fn drop(mut cb: impl FnMut()) { cb(); } drop(set);",
                vec![4_usize],
            ),
            (
                "shadowed drop future",
                "let mut took = Duration::ZERO; fn drop(future: impl std::future::Future<Output = ()>) { block_on(future); } drop(async { took = start.elapsed(); });",
                vec![4],
            ),
            (
                "tuple rest callback",
                "let mut took = Duration::ZERO; { let set = || { took = start.elapsed(); }; let (.., mut saved) = (set,); saved(); }",
                vec![4],
            ),
            (
                "tuple rest future",
                "let mut took = Duration::ZERO; { let (.., future) = (async { took = start.elapsed(); },); future.await; }",
                vec![4],
            ),
            (
                "named future callback",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; let future = async { set(); }; future.await;",
                vec![4],
            ),
            (
                "sibling match arm",
                "let mut took = Duration::ZERO; match flag { true => took = start.elapsed(), false => assert_eq!(took, Duration::ZERO), }",
                vec![4],
            ),
            ("literal false guard", "let mut took = Duration::ZERO; if false { took = start.elapsed(); }", Vec::<usize>::new()),
            (
                "qualified path",
                "let mut took = Duration::ZERO; match flag { true => took = <P as Make<u8, u16>>::start().elapsed(), false => {} }",
                vec![4],
            ),
            (
                "stored async closure future",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = set(); future.await;",
                vec![4],
            ),
            (
                "standard drop callback control",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; std::mem::drop(set);",
                Vec::<usize>::new(),
            ),
            (
                "standard drop future control",
                "let mut took = Duration::ZERO; std::mem::drop(async { took = start.elapsed(); });",
                Vec::<usize>::new(),
            ),
            (
                "inline awaited callback control",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; (async { set(); }).await;",
                vec![4],
            ),
            (
                "inline awaited async closure control",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; set().await;",
                vec![4],
            ),
            (
                "qualified path without comma control",
                "let mut took = Duration::ZERO; match flag { true => took = <P as Make>::start().elapsed(), false => {} }",
                vec![4],
            ),
            ("unknown guard control", "let mut took = Duration::ZERO; if ready() { took = start.elapsed(); }", vec![4]),
            (
                "unpolled named future control",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; let future = async { set(); };",
                Vec::<usize>::new(),
            ),
            (
                "false guarded await control",
                "let mut took = Duration::ZERO; let future = async { took = start.elapsed(); }; if false { future.await; }",
                Vec::<usize>::new(),
            ),
            (
                "unused async closure future control",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = set();",
                Vec::<usize>::new(),
            ),
            (
                "dropped async closure future control",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = set(); std::mem::drop(future);",
                Vec::<usize>::new(),
            ),
            (
                "member drop control",
                "let mut took = Duration::ZERO; struct Owner; impl Drop for Owner { fn drop(&mut self) {} } let mut set = || { took = start.elapsed(); }; drop(set);",
                Vec::<usize>::new(),
            ),
            (
                "other module drop control",
                "let mut took = Duration::ZERO; mod other { pub fn drop<T>(_: T) {} } let mut set = || { took = start.elapsed(); }; drop(set);",
                Vec::<usize>::new(),
            ),
        ];
        let mut differences = vec![];
        for (name, body, expected) in cases {
            let src = format!("#[tokio::test]\nasync fn t() {{\n    {body}\n    assert!(took < LIMIT);\n}}\n");
            let actual = std::panic::catch_unwind(|| wall_clock_lines("crates/x/src/tests.rs", &src));
            let matched = actual.as_ref().is_ok_and(|lines| lines == &expected);
            let actual = match actual {
                Ok(lines) => format!("{lines:?}"),
                Err(_) => "parser panic".to_owned(),
            };
            println!("{name}: expected {expected:?}; actual {actual}; matched {matched}");
            if !matched {
                differences.push(format!("{name}: expected {expected:?}, got {actual}"));
            }
        }
        let src = "#[test]\nfn t() {\n    let mut took = Duration::ZERO;\n    let mut set = || { took = start.elapsed(); };\n    set();\n    assert!(took < LIMIT);\n}\n";
        let found: Vec<_> = lint_file("crates/x/src/tests.rs", src, &ctx()).into_iter().filter(|hit| hit.rule == Rule::WallClock).collect();
        let covered = found.iter().any(|hit| (hit.first..=hit.last).contains(&5) || hit.gates.contains(&5));
        println!("callback invocation gate: expected covered true; actual {covered}; hits {found:?}");
        if !covered {
            differences.push("The contributing callback invocation line is outside the diagnostic evidence.".to_owned());
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn callback_alias_visits_stay_within_the_source_size() {
        for diamonds in [false, true] {
            let mut src = "fn consume<T>(_: T) {}\nfn t() {\nlet set = || {};\n".to_owned();
            let bound = src.find("let set").unwrap();
            let after = src.len();
            let mut previous = "set".to_owned();
            for index in 0..8 {
                if diamonds {
                    src.push_str(&format!("let left{index} = Some({previous});\nlet right{index} = Some({previous});\nlet joined{index} = (left{index}, right{index});\n"));
                    previous = format!("joined{index}");
                } else {
                    src.push_str(&format!("let alias{index} = ({previous}, {previous});\n"));
                    previous = format!("alias{index}");
                }
            }
            src.push_str(&format!("consume({previous});\n}}\n"));
            CALLBACK_USE_VISITS.with(|visits| visits.set(0));
            let uses = callback_uses(src.as_bytes(), "set", bound, after, src.len(), false, 0);
            let visits = CALLBACK_USE_VISITS.with(std::cell::Cell::get);
            println!("diamonds {diamonds}: {visits} visits for {} source bytes", src.len());
            assert!(visits <= src.len(), "Alias expansion must stay bounded by the input size.");
            assert!(uses.contains(&src.rfind(&previous).unwrap()), "The final invocation must remain visible.");
        }
        let src = "fn t() { let set = || {}; let a = Some(set); let b = Some(set); let (first, second) = (a, b); drop(first); consume(second); }";
        let uses = callback_uses(src.as_bytes(), "set", src.find("let set").unwrap(), src.find("let a").unwrap(), src.len(), false, 0);
        assert!(uses.contains(&src.rfind("second").unwrap()), "Distinct tuple bindings must retain their uses.");
    }

    #[test]
    fn grouped_callback_calls_and_poll_lines_preserve_clock_evidence() {
        let cases = [
            (
                "grouped async discard",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = (set)(); std::mem::drop(future);",
                false,
            ),
            (
                "grouped async await",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = ((set))(); future.await;",
                true,
            ),
            ("grouped sync call", "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; ((set))();", true),
            (
                "false guarded callback poll",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; let future = async { set(); }; if false { future.await; }",
                false,
            ),
            (
                "typed callback discard",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; std::mem::drop::<_>(set);",
                false,
            ),
            ("typed future discard", "let mut took = Duration::ZERO; std::mem::drop::<_>(async { took = start.elapsed(); });", false),
            (
                "typed shadowed drop",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; fn drop<T: FnMut()>(mut cb: T) { cb(); } drop::<_>(set);",
                true,
            ),
            (
                "callback sibling arm",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; match flag { true => set(), false => { std::mem::drop(set); assert_eq!(took, Duration::ZERO); } }",
                true,
            ),
            (
                "nested qualified path",
                "let mut took = Duration::ZERO; match flag { true => took = <<P as Make<u8, u16>>::Item as Clock>::start().elapsed(), false => {} }",
                true,
            ),
            (
                "shift operator control",
                "let mut took = Duration::ZERO; match flag { true => took = start.elapsed() * (1_u32 << n), false => {} }",
                true,
            ),
        ];
        let mut differences = vec![];
        for (name, body, reports) in cases {
            let src = format!("#[tokio::test]\nasync fn t() {{\n    {body}\n    assert!(took < LIMIT);\n}}\n");
            let expected = if reports { vec![4] } else { vec![] };
            let actual = wall_clock_lines("crates/x/src/tests.rs", &src);
            println!("{name}: expected {expected:?}; actual {actual:?}");
            if actual != expected {
                differences.push(name.to_owned());
            }
        }
        let gates = [
            (
                "block_on callee",
                "#[test]\nfn t() {\n    let mut took = Duration::ZERO;\n    block_on(\n        async { took = start.elapsed(); }\n    );\n    assert!(took < LIMIT);\n}\n",
                4,
            ),
            (
                "callback future poll",
                "#[tokio::test]\nasync fn t() {\n    let mut took = Duration::ZERO;\n    let mut set = || { took = start.elapsed(); };\n    let future = async { set(); };\n    future.await;\n    assert!(took < LIMIT);\n}\n",
                6,
            ),
        ];
        for (name, src, line) in gates {
            let hits: Vec<_> = lint_file("crates/x/src/tests.rs", src, &ctx()).into_iter().filter(|hit| hit.rule == Rule::WallClock).collect();
            let covered = hits.iter().any(|hit| (hit.first..=hit.last).contains(&line) || hit.gates.contains(&line));
            println!("{name}: expected covered true; actual {covered}; hits {hits:?}");
            if !covered {
                differences.push(name.to_owned());
            }
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn conditional_clock_bindings_keep_one_provenance_set_per_declaration() {
        let mut src = "fn t() { let mut took = Duration::ZERO;".to_owned();
        for _ in 0..24 {
            src.push_str("if flag { took = took + start.elapsed(); }");
        }
        src.push_str("assert!(took < LIMIT); }");
        let m = src.as_bytes();
        let open = src.find('{').unwrap();
        let to = src.find("assert!").unwrap();
        let bindings = value_bindings(m, open, src.rfind('}').unwrap(), to);
        let reads = |from, until| if words(m, b"start", from, until).is_empty() { vec![] } else { vec![(from, until)] };
        let reads_local = |local: &str, _, from, until| !words(m, local.as_bytes(), from, until).is_empty();
        let bound = bound_locals(m, &bindings, &reads, &reads_local);
        let total: usize = bound.iter().map(|(_, _, spans)| spans.len()).sum();
        let unique: HashSet<_> = bound.iter().flat_map(|(_, _, spans)| spans.iter().copied()).collect();
        println!("{} stored spans, {} distinct spans", total, unique.len());
        assert_eq!(total, unique.len(), "One declaration must retain each provenance span once.");
        let decl = bindings[0].1;
        let mut overwritten = bindings;
        let at = to;
        overwritten.push(((at, vec![("took".to_owned(), None)], at, at), decl, false));
        let cleared = bound_locals(m, &overwritten, &reads, &reads_local);
        assert!(cleared.is_empty(), "An unconditional fixed overwrite must clear prior sources.");
    }

    #[test]
    fn clock_callee_forms_share_poll_and_discard_filters() {
        let mut differences = vec![];
        for callee in ["std::mem::drop", "::std::mem::drop::<_>", "(std::mem::drop)", "((std::mem::drop::<_>))", "std :: mem :: drop"] {
            for shadowed in [false, true] {
                let shadow = if shadowed { "fn drop<F: FnMut()>(mut f: F) { f(); }" } else { "" };
                for future in [false, true] {
                    let value = if future { "async { took = start.elapsed(); }" } else { "|| { took = start.elapsed(); }" };
                    let src = format!(
                        "#[tokio::test]\nasync fn t() {{\nlet mut took = Duration::ZERO; {shadow} {callee}({value});\nassert!(took < LIMIT);\n}}\n"
                    );
                    let actual = wall_clock_lines("crates/x/src/tests.rs", &src);
                    if !actual.is_empty() {
                        differences.push(format!("discard {callee}, shadow {shadowed}, future {future}: {actual:?}"));
                    }
                }
            }
        }
        let bodies = [
            (
                "borrowed async callee",
                "let mut took = Duration::ZERO; let mut set = async || { took = start.elapsed(); }; let future = (&mut set)(); std::mem::drop(future);",
                false,
            ),
            ("unknown consumer", "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; consume(set);", true),
            ("method named drop", "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; owner.drop(set);", true),
            (
                "generic associated drop",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; Factory::<()>::drop(set);",
                true,
            ),
            (
                "qualified associated drop",
                "let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; <Factory as Invoke>::drop(set);",
                true,
            ),
            (
                "imported drop alias",
                "use crate::handlers::invoke as drop; let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; drop(set);",
                true,
            ),
            (
                "standard drop import",
                "use std::mem::drop; let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; drop(set);",
                false,
            ),
            (
                "standard grouped import",
                "use std::mem::{drop, forget}; let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; drop(set);",
                false,
            ),
            (
                "standard glob import",
                "use std::mem::*; let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; drop(set);",
                false,
            ),
            (
                "out of scope import",
                "{ use crate::handlers::invoke as drop; } let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; drop(set);",
                false,
            ),
        ];
        for (name, body, reports) in bodies {
            let src = format!(
                "mod handlers {{ pub fn invoke<F: FnMut()>(mut f: F) {{ f(); }} }} #[tokio::test]\nasync fn t() {{\n{body}\nassert!(took < LIMIT);\n}}\n"
            );
            let actual = wall_clock_lines("crates/x/src/tests.rs", &src);
            let expected = if reports { vec![4] } else { vec![] };
            if actual != expected {
                differences.push(format!("{name}: expected {expected:?}, actual {actual:?}"));
            }
        }
        for callee in ["block_on", "executor::block_on", "block_on::<_>", "(block_on)", "((executor::block_on::<_>))"] {
            for named in [false, true] {
                let declaration = if named { "let future = async { took = start.elapsed(); };\n" } else { "" };
                let argument = if named { "future" } else { "async { took = start.elapsed(); }" };
                let line = if named { 5 } else { 4 };
                let src = format!(
                    "#[test]\nfn t() {{\nlet mut took = Duration::ZERO;\n{declaration}{callee}(\n{argument}\n);\nassert!(took < LIMIT);\n}}\n"
                );
                let hits: Vec<_> = lint_file("crates/x/src/tests.rs", &src, &ctx()).into_iter().filter(|hit| hit.rule == Rule::WallClock).collect();
                if !hits.iter().any(|hit| (hit.first..=hit.last).contains(&line) || hit.gates.contains(&line)) {
                    differences.push(format!("poll callee {callee}, named {named}: {hits:?}"));
                }
            }
        }
        let src = "#[test]\nfn t() {\nlet mut took = Duration::ZERO;\nlet mut set = || { took = start.elapsed(); };\ninvoke(\n&mut set\n);\nassert!(took < LIMIT);\n}\n";
        let hits: Vec<_> = lint_file("crates/x/src/tests.rs", src, &ctx()).into_iter().filter(|hit| hit.rule == Rule::WallClock).collect();
        if !hits.iter().any(|hit| (hit.first..=hit.last).contains(&5) || hit.gates.contains(&5)) {
            differences.push(format!("passed callback consumer: {hits:?}"));
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn clock_assignment_arms_keep_generic_arguments() {
        let src = "#[test]\nfn t() {\n    let mut took = Duration::ZERO; match state { State::Done => took = Result::<_, ()>::Ok(start).unwrap().elapsed(), _ => {} }\n    assert!(took < LIMIT);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [4]);
    }

    #[test]
    fn clock_consumer_lines_cover_literal_callbacks_and_futures() {
        let mut differences = vec![];
        for value in ["|| { took = start.elapsed(); }", "async { took = start.elapsed(); }"] {
            let src = format!("#[test]\nfn t() {{\nlet mut took = Duration::ZERO;\nconsume(\n{value}\n);\nassert!(took < LIMIT);\n}}\n");
            let hits: Vec<_> = lint_file("crates/x/src/tests.rs", &src, &ctx()).into_iter().filter(|hit| hit.rule == Rule::WallClock).collect();
            if !hits.iter().any(|hit| (hit.first..=hit.last).contains(&4) || hit.gates.contains(&4)) {
                differences.push(format!("{value}: {hits:?}"));
            }
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn grouped_callback_carriers_keep_unused_values_unexecuted() {
        let mut differences = vec![];
        for constructor in ["Some", "Ok::<_, ()>", "Err::<(), _>", "std::boxed::Box::new", "std::rc::Rc::new", "std::sync::Arc::new"] {
            for literal in [false, true] {
                for wildcard in [false, true] {
                    let name = if wildcard { "_" } else { "saved" };
                    let discard = if wildcard { "" } else { "std::mem::drop(saved);" };
                    let body = if literal {
                        format!("let {name} = ({constructor})(|| {{ took = start.elapsed(); }}); {discard}")
                    } else {
                        format!("let set = || {{ took = start.elapsed(); }}; let {name} = ({constructor})(set); {discard}")
                    };
                    let src = format!("#[test]\nfn t() {{\nlet mut took = Duration::ZERO; {{ {body} }}\nassert!(took < LIMIT);\n}}\n");
                    let actual = wall_clock_lines("crates/x/src/tests.rs", &src);
                    if !actual.is_empty() {
                        differences.push(format!("{constructor}, literal {literal}, wildcard {wildcard}: {actual:?}"));
                    }
                }
            }
        }
        for (name, body, reports) in [
            ("consumed literal carrier", "let mut saved = (Some)(|| { took = start.elapsed(); }); invoke(&mut saved); std::mem::drop(saved);", true),
            ("opaque constructor", "let saved = (Factory::new)(|| { took = start.elapsed(); }); std::mem::drop(saved);", true),
            (
                "guarded carrier use",
                "let mut saved = (Some)(|| { took = start.elapsed(); }); if false { invoke(&mut saved); } std::mem::drop(saved);",
                false,
            ),
            (
                "moved carrier capture",
                "let mut saved = (std::boxed::Box::new)(move || { took = start.elapsed(); }); saved(); std::mem::drop(saved);",
                false,
            ),
            (
                "polled async carrier",
                "let mut saved = (std::boxed::Box::new)(async || { took = start.elapsed(); }); saved().await; std::mem::drop(saved);",
                true,
            ),
            (
                "unpolled async carrier",
                "let mut saved = (std::boxed::Box::new)(async || { took = start.elapsed(); }); let future = saved(); std::mem::drop(future); std::mem::drop(saved);",
                false,
            ),
            ("opaque async consumer", "invoke_async(async || { took = start.elapsed(); });", true),
            ("discarded async callback", "std::mem::drop(async || { took = start.elapsed(); });", false),
            ("unpolled immediate async callback", "let future = (async || { took = start.elapsed(); })(); std::mem::drop(future);", false),
        ] {
            let src = format!("#[tokio::test]\nasync fn t() {{\nlet mut took = Duration::ZERO; {body}\nassert!(took < LIMIT);\n}}\n");
            let actual = wall_clock_lines("crates/x/src/tests.rs", &src);
            let expected = if reports { vec![4] } else { vec![] };
            if actual != expected {
                differences.push(format!("{name}: expected {expected:?}, actual {actual:?}"));
            }
        }
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn time_bounds_in_test_code_are_reported() {
        let cases = [
            "#[test]\nfn t() {\n    let start = Instant::now();\n    assert!(start.elapsed() < Duration::from_millis(400), \"took {:?}\", start.elapsed());\n}\n",
            "#[test]\nfn t() {\n    let took = t0.elapsed(); let ms = took.as_millis();\n    assert!(ms < 50);\n}\n",
            "#[test]\nfn t() {\n    let mut done = false;\n    assert!(std::time::Instant::now() < deadline, \"the worker never finished\");\n}\n",
            "#[test]\nfn t() {\n    let a = SystemTime::now();\n    assert!(a.duration_since(b).unwrap() <= Duration::from_secs(1));\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(rx.recv_timeout(D).is_err(), \"nothing is sent\");\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(rx.recv_timeout(D), Err(RecvTimeoutError::Timeout));\n}\n",
            "#[tokio::test]\nasync fn t() {\n    let x = 1;\n    assert!(tokio::time::timeout(D, f()).await.is_err());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(cv.wait_timeout(g, D).unwrap().1.timed_out());\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert_eq!(result, Err(RecvTimeoutError::Timeout));\n}\n",
            "#[test]\nfn t() {\n    let end = Instant::now();\n    assert!(end.duration_since(start) < D);\n}\n",
            "#[test]\nfn t() {\n    let (guard, wait) = cv.wait_timeout(guard, WAIT).unwrap();\n    assert!(wait.timed_out());\n}\n",
            "#[test]\nfn t() {\n    let late = rx.recv_timeout(WAIT).is_err();\n    assert!(late);\n}\n",
            "#[test]\nfn t() {\n    let r = rx.recv_timeout(WAIT); let late = r.is_err();\n    assert!(late);\n}\n",
            "#[test]\nfn t() {\n    let late = rx.recv_timeout(timeout_for(ready == false)).is_err();\n    assert!(late);\n}\n",
            "#[test]\nfn t() {\n    let mut stamp = fixed; stamp = Instant::now();\n    assert!(stamp < deadline);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; { took = start.elapsed(); }\n    assert!(took < WAIT);\n}\n",
            "#[test]\nfn t() {\n    let id = 1;\n    assert!(rx.recv_timeout(timeout_for(id).unwrap()).is_err());\n}\n",
            "#[test]\nfn t() {\n    let wait = WAIT;\n    assert!(rx.recv_timeout(wait).is_err() && ready.unwrap());\n}\n",
            "#[test]\nfn t() {\n    let elapsed = start.elapsed();\n    assert!(elapsed != Duration::ZERO);\n}\n",
            "#[test]\nfn t() {\n    let result = cv.wait_timeout(guard, WAIT); let (_, wait) = result.unwrap();\n    assert!(wait.timed_out());\n}\n",
            "#[test]\nfn t() {\n    let ready = false;\n    assert!(!ready && rx.recv_timeout(WAIT).is_err());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(rx.recv_timeout(WAIT).is_err() && other.recv_timeout(WAIT).is_ok());\n}\n",
            "#[test]\nfn t() {\n    let ready = false;\n    assert_ne!(rx.recv_timeout(WAIT).is_err(), false);\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert!(result.is_err() != false);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); if ready { took = Duration::ZERO; }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); match ready { true => { took = Duration::ZERO; } false => {} }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); for _ in counts { took = Duration::ZERO; }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); let set = || { took = Duration::ZERO; };\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    counts.iter().for_each(|took| { let took = start.elapsed(); assert!(took < LIMIT); });\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert!(matches!(result, Err(RecvTimeoutError::Timeout)));\n}\n",
            "#[test]\nfn t() {\n    use tokio::time::Instant;\n    assert!(std::time::Instant::now() < deadline);\n}\n",
            // A clock reading assigned in a branch, loop or closure may reach the assertion.
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; if ready() { took = start.elapsed(); }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; if ready() { took = start.elapsed() }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; if ready() { took = FIXED; } else { took = start.elapsed(); }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; match state { State::Done => { took = start.elapsed(); } _ => {} }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; for _ in counts { took = start.elapsed(); }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); if c { took = Duration::ZERO }\n    assert!(took < LIMIT);\n}\n",
            // Sibling match arms are alternatives: a fixed value in a later arm does not hide a clock reading in an earlier one.
            "#[test]\nfn t() {\n    let took; match state { State::Done => { took = start.elapsed(); } _ => { took = FIXED; } }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; match state { State::Done => { took = FIXED; } _ => { took = start.elapsed(); } }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; match state { State::Done => took = start.elapsed(), _ => took = FIXED, }\n    assert!(took < LIMIT);\n}\n",
            // A closure that borrows the local and is called writes the outer value.
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; let mut set = || { took = start.elapsed(); }; set();\n    assert!(took < LIMIT);\n}\n",
        ];
        for src in cases {
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [4], "{src}");
        }
        let helper = "#[cfg(test)]\nmod tests {\n    fn wait(start: Instant) {\n        assert!(start.elapsed() < Duration::from_secs(60), \"still waiting\");\n    }\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/lib.rs", helper), [4], "a helper in test code is test code");
        // The hit runs through the compared operand, and the local it reads counts as a change to it.
        let spread = "#[test]\nfn t() {\n    let took = start.elapsed();\n    assert_eq!(\n        took,\n        Duration::ZERO,\n        \"message\",\n    );\n}\n";
        let found: Vec<Hit> = lint_file("crates/x/src/tests.rs", spread, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        assert_eq!(found.iter().map(|h| (h.line, h.last, h.gates.clone())).collect::<Vec<_>>(), [(4, 6, vec![3])]);
        // Each `let` of a chain of locals counts as a change to the hit.
        let chain =
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    let other = 2;\n    let ms = took.as_millis();\n    assert!(ms < 50);\n}\n";
        let found: Vec<Hit> = lint_file("crates/x/src/tests.rs", chain, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        assert_eq!(found.iter().map(|h| (h.line, h.gates.clone())).collect::<Vec<_>>(), [(6, vec![3, 5])]);
        // A clock local that a nested block shadows with another value is read again after the block.
        let shadowed = "#[test]\nfn t() {\n    let took = start.elapsed();\n    {\n        let took = 3;\n        assert_eq!(took, 3);\n    }\n    assert!(took < D);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", shadowed), [8]);
    }

    #[test]
    fn counts_inputs_and_messages_are_not_time_bounds() {
        let cases = [
            "#[test]\nfn t() {\n    let n = run();\n    assert_eq!(n.reads, 3);\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(rx.recv_timeout(D).is_ok(), \"the worker reports\");\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(rx.recv_timeout(WAIT).unwrap(), \"done\");\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(read_until(from, Some(Instant::now())), Ok(1));\n}\n",
            "#[test]\nfn t() {\n    let now = Instant::now();\n    assert!(cache.expired(now));\n}\n",
            "#[test]\nfn t() {\n    let t0 = Instant::now();\n    assert_eq!(run(), 3, \"took {:?}\", t0.elapsed());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(clock.now(), 5);\n    assert_eq!(MyInstant::now(), 5);\n}\n",
            "#[test]\nfn t() {\n    let t = Instant::now();\n    let t = run();\n    assert_eq!(t, 3);\n}\n",
            "#[test]\nfn t() {\n    let took = Instant::now();\n    assert_eq!(report.took, 3);\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(config.timeout(5).is_err());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(!cv.wait_timeout(g, D).unwrap().1.timed_out());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(rx.recv_timeout(D), Err(RecvTimeoutError::Disconnected));\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(!rx.recv_timeout(WAIT).is_err());\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_ne!(rx.recv_timeout(WAIT), Err(RecvTimeoutError::Timeout));\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(parsed.duration_since(UNIX_EPOCH).unwrap(), Duration::from_secs(5));\n}\n",
            "#[test]\nfn t() {\n    let value = 3;\n    {\n        let value = start.elapsed();\n        log(value);\n    }\n    assert_eq!(value, 3);\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert!(rx.recv_timeout(WAIT).unwrap().is_err(), \"the worker reports a failure\");\n}\n",
            "#[test]\nfn t() {\n    let r = rx.recv_timeout(WAIT).unwrap();\n    assert!(r.is_err());\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert_eq!(result.is_err(), false);\n}\n",
            "#[test]\nfn t() {\n    let r = rx.recv_timeout(WAIT); let ok = r.is_ok();\n    assert!(ok);\n}\n",
            "#[test]\nfn t() {\n    let x = 1;\n    assert_eq!(cache.get::<Entry>(Instant::now()), expected);\n}\n",
            "#[test]\nfn t() {\n    let mut stamp = Instant::now(); stamp = fixed;\n    assert_eq!(stamp, fixed);\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT); let payload = result.unwrap();\n    assert!(payload.is_err());\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert!((result).expect(\"a reply\").is_err());\n}\n",
            "#[test]\nfn t() {\n    let received = !rx.recv_timeout(WAIT).is_err();\n    assert!(received);\n}\n",
            "#[test]\nfn t() {\n    let received = rx.recv_timeout(WAIT).is_err() == false;\n    assert!(received);\n}\n",
            "#[test]\nfn t() {\n    let took = 3;\n    { let mut took = Duration::ZERO; took = start.elapsed(); log(took); }\n    assert_eq!(took, 3);\n}\n",
            "#[test]\nfn t() {\n    let wait = WAIT;\n    assert!((rx.recv_timeout(wait)).unwrap().is_err());\n}\n",
            "#[tokio::test]\nasync fn t() {\n    assert!(tokio::time::Instant::now() < deadline);\n}\n",
            "#[tokio::test]\nasync fn t() {\n    let start = tokio::time::Instant::now();\n    assert!(start.elapsed() < LIMIT);\n}\n",
            "use tokio::time::Instant;\n#[tokio::test]\nasync fn t() {\n    assert!(Instant::now() < deadline);\n}\n",
            "use tokio::{time::{Instant, sleep}};\n#[tokio::test]\nasync fn t() {\n    let start = Instant::now();\n    assert!(start.elapsed() < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    counts.iter().for_each(|took| assert_eq!(*took, 3));\n}\n",
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    for took in counts { assert_eq!(took, 3); }\n}\n",
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    match count { Some(took) => assert_eq!(took, 3), None => {} }\n}\n",
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    if let Some(took) = count { assert_eq!(took, 3); }\n}\n",
            "#[test]\nfn t() {\n    assert!(rx.recv_timeout(WAIT).is_ok() && other.is_err());\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert!(result.is_ok() && other.is_err());\n}\n",
            "#[test]\nfn t() {\n    assert!(cv.wait_timeout(g, WAIT).is_err());\n}\n",
            "#[test]\nfn t() {\n    let result = cv.wait_timeout(g, WAIT);\n    assert!(result.is_err());\n}\n",
            "#[test]\nfn t() {\n    assert!(!ready && !rx.recv_timeout(WAIT).is_err());\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed();\n    if ready { took = Duration::ZERO; assert_eq!(took, Duration::ZERO); }\n}\n",
            "#[test]\nfn t() -> Result<(), Error> {\n    assert!(rx.recv_timeout(WAIT)?.is_err());\n    Ok(())\n}\n",
            "#[test]\nfn t() -> Result<(), Error> {\n    let result = rx.recv_timeout(WAIT)?;\n    assert!(result.is_err());\n    Ok(())\n}\n",
            "#[test]\nfn t() {\n    assert!(rx.recv_timeout(WAIT) != Err(RecvTimeoutError::Timeout));\n}\n",
            "#[test]\nfn t() {\n    let result = rx.recv_timeout(WAIT);\n    assert!(Err(RecvTimeoutError::Timeout) != result);\n}\n",
            "#[test]\nfn t() {\n    let start = Instant::now(); let took;\n    { let start = Duration::ZERO; took = start; }\
             \n    assert_eq!(took, Duration::ZERO);\n}\n",
            "#[tokio::test(start_paused = true)]\nasync fn t() {\n    assert!(tokio::time::timeout(D, f()).await.is_err());\n}\n\
             #[tokio::test(flavor = \"current_thread\", start_paused = true)]\nasync fn u() {\
             \n    assert!(tokio::time::timeout(D, f()).await.is_err());\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; if ready() { took = FIXED; }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; if ready() { took = FIXED; } else { took = Duration::ZERO }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = start.elapsed(); if ready() { took = start.elapsed(); }\n    took = FIXED;\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; match state { State::Done => { took = FIXED; } _ => { took = Duration::ZERO; } }\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let took; match state { State::Done => took = FIXED, _ => took = Duration::ZERO, }\n    assert!(took < LIMIT);\n}\n",
            // A move closure writes its own copy, and a closure that is never called writes nothing.
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; let mut set = move || { took = start.elapsed(); }; set();\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; let _ = || { took = start.elapsed(); };\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let mut took = Duration::ZERO; let set = || { took = start.elapsed(); };\n    assert!(took < LIMIT);\n}\n",
        ];
        for src in cases {
            assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), Vec::<usize>::new(), "{src}");
        }
    }

    #[test]
    fn an_assertion_inside_a_failure_message_is_not_a_time_bound() {
        let src = "#[test]\nfn t() {\n\
            assert_eq!(compute(), 42, \"diagnostic: {:?}\", { assert!(start.elapsed() < D); });\n\
            assert!({ assert_eq!(compute(), 42, \"diagnostic: {:?}\", { assert!(start.elapsed() < D); }); ready });\n\
            assert_eq!({ assert!(rx.recv_timeout(D).is_err()); compute() }, 42);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [5]);
    }

    #[test]
    fn a_nested_assertion_checks_the_clock_on_its_own_line() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "#[test]\nfn t() {\n    let limit = LIMIT;\n    assert_eq!({\n",
            "        assert!(start.elapsed() < limit);\n        compute()\n    }, 42);\n}\n",
        );
        assert_eq!(wall_clock_lines(path, src), [5]);
        let allowed = src.replace("        assert!", "        // test-lint: allow wall-clock a guard against a hung worker\n        assert!");
        assert!(wall_clock_lines(path, &allowed).is_empty());
        let local = src.replace("limit = LIMIT", "took = start.elapsed()").replace("start.elapsed() < limit", "took < LIMIT");
        assert_eq!(wall_clock_lines(path, &local), [5]);
        let wait = src.replace("start.elapsed() < limit", "rx.recv_timeout(limit).is_err()");
        assert_eq!(wall_clock_lines(path, &wait), [5]);
    }

    #[test]
    fn wall_clock_traces_clock_locals_inside_assertion_operands() {
        let src = concat!(
            "#[test]\nfn t() {\n",
            "    assert!({ let took = start.elapsed(); took < LIMIT });\n",
            "    assert_eq!({ let took = start.elapsed(); compute() }, 42);\n",
            "    assert_eq!({ let stamp = std::time::Instant::now(); stamp }, expected);\n",
            "    assert!({ let took = start.elapsed(); let took = Duration::ZERO; took < LIMIT });\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [3, 5]);
    }

    #[test]
    fn wall_clock_keeps_timeout_import_gates_for_mixed_assertions() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "use tokio::time::timeout as wait;\n",
            "#[tokio::test]\nasync fn t() {\n",
            "    assert!(std::time::Instant::now() < deadline && wait(D, work()).await.is_err());\n",
            "}\n",
        );
        let hits: Vec<_> = lint_file(path, src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].first, 4);
        assert!(touches(&hits[0], Some(&BTreeSet::from([1]))));
    }

    #[test]
    fn wall_clock_ignores_unrelated_wait_import_gates() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "use tokio::time::timeout as wait;\n",
            "#[tokio::test]\nasync fn t() {\n",
            "    assert!(rx.recv_timeout(D).is_err() && wait(D, work()).await.is_ok());\n",
            "    let successful = wait(D, work()).await.is_ok();\n",
            "    assert!(rx.recv_timeout(D).is_err() && successful);\n",
            "}\n",
        );
        let hits: Vec<_> = lint_file(path, src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        assert_eq!(hits.iter().map(|h| h.first).collect::<Vec<_>>(), [4, 6]);
        assert!(hits.iter().all(|h| !touches(h, Some(&BTreeSet::from([1, 5])))));
    }

    #[test]
    fn wall_clock_recognizes_elapsed_after_comment_or_whitespace() {
        let src = "#[test]\nfn t() {\n    assert!(start. /* read */ elapsed() < D);\n    assert!(start. elapsed() < D);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [3, 4]);
    }

    #[test]
    fn wall_clock_does_not_confuse_ranges_with_method_calls() {
        let src = concat!(
            "#[test]\nfn t() {\n",
            "    assert_eq!(0.. elapsed(), expected_range());\n",
            "    assert_eq!(0.. /* limit */ elapsed(), expected_range());\n",
            "    assert!(start. elapsed() < D);\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [5]);
    }

    #[test]
    fn wall_clock_counts_edits_to_cfg_attributes_on_clock_imports() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "#[cfg(all())]\n",
            "use std::time::Instant;\n",
            "mod tests {\n",
            "    #[cfg(all())]\n",
            "    use super::Instant;\n",
            "    #[test]\n",
            "    fn t() { assert!(Instant::now() < D); }\n",
            "}\n",
        );
        let hits: Vec<_> = lint_file(path, src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        assert_eq!(hits.len(), 1);
        for line in [1, 2, 4, 5] {
            assert!(touches(&hits[0], Some(&BTreeSet::from([line]))), "line {line} contributes to the clock import");
        }
    }

    #[test]
    fn wall_clock_ignores_disabled_imports() {
        let src = concat!(
            "use tokio::time::Instant;\n",
            "#[cfg(any())]\nuse std::time::Instant;\n",
            "#[tokio::test(start_paused = true)]\nasync fn t() {\n",
            "    assert!(Instant::now() < D);\n",
            "    #[cfg(all(unix, any()))]\n    use std::time::{Instant};\n",
            "    assert!(Instant::now() < D);\n",
            "    { use std::time::Instant; assert!(Instant::now() < D); }\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [10]);
    }

    #[test]
    fn wall_clock_skips_statements_before_a_negated_tail() {
        let src = concat!(
            "#[test]\nfn t() {\n",
            "    assert!({ if start.elapsed() < D { observe(); } !ready() });\n",
            "    assert!({ { clock_start() }.elapsed() < D });\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [4]);
    }

    #[test]
    fn wall_clock_respects_callable_locals_shadowing_timeout_imports() {
        let src = concat!(
            "use tokio::time::timeout as wait;\n",
            "#[tokio::test]\nasync fn t() {\n",
            "    assert!(wait(D, work()).await.is_err());\n",
            "    {\n",
            "        let wait = |_, _| async { Err::<(), ()>(()) };\n",
            "        assert!(wait(D, work()).await.is_err());\n",
            "        let timeout = wait;\n",
            "        assert!(timeout(D, work()).await.is_err());\n",
            "    }\n",
            "    assert!(wait(D, work()).await.is_err());\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [4, 11]);
    }

    #[test]
    fn wall_clock_ignores_stringified_tokens_and_discarded_block_values() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "#[test]\nfn t() {\n",
            "    let took = start.elapsed();\n",
            "    let label = stringify!(took);\n",
            "    assert_eq!(label, expected);\n",
            "    assert_eq!(stringify!(std::time::Instant::now()), expected);\n",
            "    let answer = { let _ = std::time::Instant::now(); compute() };\n",
            "    assert_eq!(answer, 42);\n",
            "    let value = { let elapsed = start.elapsed(); elapsed };\n",
            "    assert!(value < LIMIT);\n",
            "    assert!(start.elapsed() < LIMIT);\n",
            "    assert_eq!({ let _ = std::time::Instant::now(); compute() }, 42);\n",
            "    assert_eq!(stringify!(assert!(start.elapsed() < LIMIT)), expected);\n",
            "    let answer = ({ if start.elapsed() < LIMIT { observe(); } compute() });\n",
            "    assert_eq!(answer, 42);\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines(path, src), [10, 11]);
    }

    #[test]
    fn wall_clock_resolves_imports_in_the_callers_module_and_gates_import_edits() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "use tokio::time;\n",
            "#[test]\nfn root() { assert_eq!(time::Instant::now(), expected); }\n",
            "mod nested {\n",
            "    mod time { pub use std::time::Instant; }\n",
            "    #[test]\n    fn child() { assert_eq!(time::Instant::now(), expected); }\n",
            "}\n",
            "mod alias {\n",
            "    use std::time as clock;\n",
            "    #[test]\n    fn child() { assert_eq!(clock::Instant::now(), expected); }\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines(path, src), [7, 12]);
        let hits = lint_file(path, src, &ctx());
        let alias = hits.iter().find(|h| h.rule == Rule::WallClock && h.first == 12).unwrap();
        assert!(touches(alias, Some(&BTreeSet::from([10]))));
        assert!(!touches(alias, Some(&BTreeSet::from([1]))));
        let direct = src
            .replace("use tokio::time;", "use tokio::time::Instant;")
            .replace("time::Instant::now(), expected); }\nmod nested", "Instant::now(), expected); }\nmod nested")
            .replace("    use std::time as clock;", "    use std::time::Instant;")
            .replace("clock::Instant::now()", "Instant::now()");
        assert_eq!(wall_clock_lines(path, &direct), [7, 12]);
        let hits = lint_file(path, &direct, &ctx());
        let bare = hits.iter().find(|h| h.rule == Rule::WallClock && h.first == 12).unwrap();
        assert!(touches(bare, Some(&BTreeSet::from([10]))));
        assert!(!touches(bare, Some(&BTreeSet::from([1]))));
        let shadow = "use tokio::time;\n#[test]\nfn t() {\n    mod time { pub use std::time::Instant; }\n    assert!(time::Instant::now() < D);\n}\n";
        assert_eq!(wall_clock_lines(path, shadow), [5]);
    }

    #[test]
    fn wall_clock_resolves_explicit_parent_imports_and_earlier_reads() {
        let path = "crates/x/src/tests.rs";
        let child = concat!(
            "use tokio::time::Instant;\n",
            "mod nested {\n",
            "    IMPORT\n",
            "    #[test]\n",
            "    fn child() { assert_eq!(CLOCK::now(), expected); }\n",
            "}\n",
        );
        for (import, clock) in [("use super::Instant;", "Instant"), ("use super::*;", "Instant"), ("use super::Instant as Clock;", "Clock")] {
            let tokio = child.replace("IMPORT", import).replace("CLOCK", clock);
            assert!(wall_clock_lines(path, &tokio).is_empty(), "{import}");
            let std = tokio.replace("tokio::time", "std::time");
            let hits = lint_file(path, &std, &ctx());
            let hit = hits.iter().find(|h| h.rule == Rule::WallClock).unwrap();
            assert!(touches(hit, Some(&BTreeSet::from([1]))), "{import}");
            assert!(touches(hit, Some(&BTreeSet::from([3]))), "{import}");
        }
        let shadow = concat!(
            "use tokio::time::Instant;\n",
            "#[test]\nfn t() {\n",
            "    let stamp = Instant::now();\n",
            "    {\n",
            "        use std::time::Instant;\n",
            "        assert_eq!(stamp, expected);\n",
            "        assert_eq!(Instant::now(), expected);\n",
            "    }\n}\n",
        );
        assert_eq!(wall_clock_lines(path, shadow), [8]);
        let glob = concat!(
            "use std::time::Instant;\n",
            "mod nested {\n",
            "    use super::*;\n",
            "    use tokio::time::Instant;\n",
            "    #[tokio::test(start_paused = true)]\n",
            "    async fn child() { assert_eq!(Instant::now(), expected); }\n",
            "}\n",
        );
        assert!(wall_clock_lines(path, glob).is_empty());
        let std = glob.replace("std::time::Instant", "tokio::time::Instant").replace("    use tokio::time::Instant;", "    use std::time::Instant;");
        assert_eq!(wall_clock_lines(path, &std), [6]);
    }

    #[test]
    fn wall_clock_recognizes_imported_timeout_aliases_and_wildcard_errors() {
        let path = "crates/x/src/tests.rs";
        let src = concat!(
            "use tokio::time as clock;\n",
            "#[tokio::test]\nasync fn t() {\n",
            "    assert!(clock::timeout(D, work()).await.is_err());\n",
            "    assert!(matches!(rx.recv_timeout(D), Err(_)));\n",
            "    assert!(matches!(rx.recv_timeout(D), Err(..)));\n",
            "    assert!(matches!(rx.recv_timeout(D), Err(RecvTimeoutError::Disconnected)));\n",
            "}\n",
            "#[tokio::test(start_paused = true)]\nasync fn paused() {\n",
            "    assert!(clock::timeout(D, work()).await.is_err());\n",
            "}\n",
            "mod child {\n",
            "    mod clock { pub use crate::timeout; }\n",
            "    #[tokio::test]\n",
            "    async fn t() { assert!(clock::timeout(D, work()).await.is_err()); }\n",
            "}\n",
            "#[tokio::test]\n",
            "async fn direct() {\n",
            "    use tokio::time::timeout as wait;\n",
            "    assert!(matches!(wait(D, work()).await, Err(..)));\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines(path, src), [4, 5, 6, 21]);
        let hits = lint_file(path, src, &ctx());
        let module = hits.iter().find(|h| h.rule == Rule::WallClock && h.first == 4).unwrap();
        assert!(touches(module, Some(&BTreeSet::from([1]))));
        let function = hits.iter().find(|h| h.rule == Rule::WallClock && h.first == 21).unwrap();
        assert!(touches(function, Some(&BTreeSet::from([20]))));
        let shadowed = concat!(
            "#[test]\nfn t() {\n",
            "    let r = rx.recv_timeout(D);\n",
            "    assert!({ let r = operation(); r.is_err() });\n",
            "    assert!(r.is_err());\n",
            "    let r = operation();\n",
            "    assert!({ let r = rx.recv_timeout(D); r.is_err() });\n",
            "    assert!(r.is_err());\n",
            "}\n",
        );
        assert_eq!(wall_clock_lines(path, shadowed), [5, 7]);
    }

    #[test]
    fn a_struct_field_label_does_not_read_a_clock_local() {
        let path = "crates/x/src/tests.rs";
        let labeled = concat!(
            "#[test]\nfn t() {\n    let took = start.elapsed();\n",
            "    let report = Report { took: Duration::ZERO };\n    assert_eq!(report.took, Duration::ZERO);\n}\n",
        );
        assert!(wall_clock_lines(path, labeled).is_empty());
        let shorthand =
            "#[test]\nfn t() {\n    let took = start.elapsed();\n    let report = Report { took };\n    assert!(report.took < LIMIT);\n}\n";
        assert_eq!(wall_clock_lines(path, shorthand), [5]);
        let json = "#[test]\nfn t() {\n    let key = start.elapsed();\n    assert_eq!(json!({ key: 42 }), expected);\n}\n";
        assert_eq!(wall_clock_lines(path, json), [4]);
    }

    #[test]
    fn a_tuple_rest_pattern_tracks_the_bound_elements() {
        let path = "crates/x/src/tests.rs";
        let skipped = "#[test]\nfn t() {\n    let (.., answer) = (start.elapsed(), 0, compute());\n    assert_eq!(answer, 42);\n}\n";
        assert!(wall_clock_lines(path, skipped).is_empty());
        let cases = [
            "#[test]\nfn t() {\n    let (.., took) = (0, compute(), start.elapsed());\n    assert!(took < LIMIT);\n}\n",
            "#[test]\nfn t() {\n    let (took, ..) = (start.elapsed(), 0, 1);\n    assert!(took < LIMIT);\n}\n",
        ];
        for src in cases {
            assert_eq!(wall_clock_lines(path, src), [4], "{src}");
        }
    }

    #[test]
    fn a_bare_timeout_call_is_tokios_unless_the_file_defines_one() {
        let path = "crates/x/src/tests.rs";
        let test = "#[tokio::test]\nasync fn t() {\n    assert!(timeout(D, f()).await.is_err());\n}\n";
        for import in [
            "use tokio::time::timeout;",
            "use tokio::time::{timeout, Duration};",
            "use tokio::{time::{timeout}};",
            "use tokio::time::*;",
            "use crate::test_support::timeout;",
        ] {
            assert_eq!(wall_clock_lines(path, &format!("{import}\n{test}")), [4], "{import}");
        }
        let helper = "async fn timeout(d: Duration, f: F) -> Result<(), ()> { f.await }";
        assert!(wall_clock_lines(path, &format!("{helper}\n{test}")).is_empty());
    }

    #[test]
    fn removing_a_paused_clock_attribute_changes_the_wait_hit() {
        let path = "crates/x/src/tests.rs";
        let src = "#[cfg(test)]\n#[tokio::test]\nasync fn t() {\n    assert!(tokio::time::timeout(D, f()).await.is_err());\n}\n";
        let paused = src.replace("#[tokio::test]", "#[tokio::test(start_paused = true)]");
        assert!(wall_clock_lines(path, &paused).is_empty());
        let found: Vec<_> = lint_file(path, src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
        let [hit] = found.as_slice() else { panic!("expected one wall-clock hit, got {found:?}") };
        assert_eq!(hit.gates, [2]);
        assert_eq!((hit.first, hit.last), (4, 4));
        assert!(touches(hit, Some(&[2].into_iter().collect())));
        let allowed = src.replace("    assert!", "    // test-lint: allow wall-clock checks the deadline itself\n    assert!");
        assert!(wall_clock_lines(path, &allowed).is_empty());

        for (attr, prefix) in [("#[test]", ""), ("#[tokio::test]", "async ")] {
            let src = format!("#[allow(unused_variables)]\n{attr}\n{prefix}fn t() {{\n    assert!(rx.recv_timeout(D).is_err());\n}}\n");
            let found: Vec<_> = lint_file(path, &src, &ctx()).into_iter().filter(|h| h.rule == Rule::WallClock).collect();
            let [hit] = found.as_slice() else { panic!("expected one wall-clock hit, got {found:?}") };
            assert!(hit.gates.is_empty(), "{src}");
        }
    }

    #[test]
    fn an_imported_tokio_time_module_uses_tokios_clock() {
        let path = "crates/x/src/tests.rs";
        for (import, module) in [
            ("use tokio::time;", "time"),
            ("use tokio::time as time;", "time"),
            ("use tokio::time as tt;", "tt"),
            ("use tokio::{time, task};", "time"),
            ("use tokio::{time as tt, task};", "tt"),
            ("use tokio::time::{self, Duration};", "time"),
            ("use tokio::time::{self as clock, Duration};", "clock"),
        ] {
            let src = format!(
                "{import}\n#[tokio::test(start_paused = true)]\nasync fn t() {{\n\
                 assert!({module}::Instant::now() < deadline);\n\
                 assert!(std::time::Instant::now() < std_deadline);\n\
                 {{ use std::time; assert!(time::Instant::now() < std_deadline); }}\n\
                 {{ use std::time::{{self, Duration}}; assert!(time::Instant::now() < std_deadline); }}\n\
                 {{ use std::time::{{self as {module}, Duration}}; assert!({module}::Instant::now() < std_deadline); }}\n}}\n"
            );
            assert_eq!(wall_clock_lines(path, &src), [5, 6, 7, 8], "{src}");
        }
        let std = "use std::time;\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    assert!(time::Instant::now() < deadline);\n}\n";
        assert_eq!(wall_clock_lines(path, std), [4]);
    }

    #[test]
    fn a_copied_clock_local_resolves_where_it_is_read() {
        let src = "#[test]\nfn t() {\n\
            let took = start.elapsed();\n\
            let fixed = { let took = Duration::ZERO; took };\n\
            assert_eq!(fixed, Duration::ZERO);\n\
            let count = { let took: u32; 0 };\n\
            assert_eq!(count, 0);\n\
            let shown = { let x = 1; took };\n\
            assert!(shown < D);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [9]);
    }

    #[test]
    fn a_destructured_clock_read_follows_its_tuple_element() {
        let src = "#[test]\nfn t() {\n\
            let (_, answer) = (start.elapsed(), compute());\n\
            assert_eq!(answer, 42);\n\
            let (took, _) = (start.elapsed(), compute());\n\
            assert!(took < D);\n\
            let pair = (start.elapsed(), compute());\n\
            let (copied, _) = pair;\n\
            assert!(copied < D);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [6, 9]);
    }

    #[test]
    fn a_grouped_disjunction_preserves_a_timeout_conjunct() {
        let src = "#[test]\nfn t() {\n\
            assert!(rx.recv_timeout(D).is_err() && (state_a || state_b));\n\
            assert!(rx.recv_timeout(D).is_err() || state_a);\n\
            assert!((rx.recv_timeout(D).is_err() || state_a) && state_b);\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [3]);
    }

    #[test]
    fn a_negated_match_on_any_success_requires_a_wait_error() {
        let path = "crates/x/src/tests.rs";
        for payload in ["_", ".."] {
            let src = format!(
                "#[test]\nfn t() {{\n    assert!(!matches!(rx.recv_timeout(D), Ok({payload})));\n\
                 assert!(matches!(rx.recv_timeout(D), Ok({payload})));\n}}\n"
            );
            assert_eq!(wall_clock_lines(path, &src), [3], "{src}");
        }
        let specific = "#[test]\nfn t() {\n    assert!(!matches!(rx.recv_timeout(D), Ok(true)));\n}\n";
        assert!(wall_clock_lines(path, specific).is_empty());
        let named = "#[test]\nfn t() {\n    const v: u8 = 7;\n    assert!(!matches!(rx.recv_timeout(D), Ok(v)));\n}\n";
        assert!(wall_clock_lines(path, named).is_empty());
    }

    #[test]
    fn an_extracted_wait_error_can_be_checked_for_timeout() {
        let src = "#[test]\nfn t() {\n\
            assert_eq!(rx.recv_timeout(D).unwrap_err(), RecvTimeoutError::Timeout);\n\
            let e = rx.recv_timeout(D).unwrap_err();\n\
            assert_eq!(e, RecvTimeoutError::Timeout);\n\
            assert!(matches!(e, RecvTimeoutError::Timeout));\n\
            assert_eq!(RecvTimeoutError::Timeout, rx.recv_timeout(D).expect_err(\"no reply\"));\n\
            assert_eq!(rx.recv_timeout(D).unwrap(), x);\n\
            assert_eq!(rx.recv_timeout(D).unwrap_err(), RecvTimeoutError::Disconnected);\n\
            assert_ne!(e, RecvTimeoutError::Timeout);\n\
            assert!(matches!(e, RecvTimeoutError::Disconnected));\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [3, 5, 6, 7]);
    }

    #[test]
    fn time_bounds_outside_test_code_are_not_reported() {
        let shipped = "pub fn wait(start: Instant) {\n    assert!(start.elapsed() < LIMIT);\n}\n#[cfg(test)]\nmod tests {}\n";
        assert_eq!(wall_clock_lines("crates/x/src/lib.rs", shipped), Vec::<usize>::new());
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", shipped), [2], "the same code in a test file is test code");
    }

    #[test]
    fn an_allow_with_a_reason_exempts_a_time_bound() {
        let src = "#[test]\nfn t() {\n    // test-lint: allow wall-clock a 60 s guard against a hung worker\n    assert!(start.elapsed() < Duration::from_secs(60));\n    assert!(start.elapsed() < Duration::from_secs(60)); // test-lint: allow wall-clock\n}\n";
        assert_eq!(wall_clock_lines("crates/x/src/tests.rs", src), [5], "an allow without a reason exempts nothing");
    }

    #[test]
    fn reading_rust_source_is_reported_outside_the_audits() {
        let bad = "#[test]\nfn t() {\n    let src = include_str!(\"../lib.rs\");\n    assert_eq!(src.matches(\"x\").count(), 1);\n}\n";
        assert_eq!(hits(bad), [(3, "reads-source")]);
        let walk = "#[test]\nfn t() {\n    let n = files().filter(|p| p.ends_with(\".rs\")).count();\n    assert_eq!(n, 4);\n}\n";
        assert_eq!(hits(walk), [(3, "reads-source")]);
        assert_eq!(hits_in(SOURCE_AUDITS[0], bad, &ctx()), []);
        let data = "#[test]\nfn t() {\n    let s = include_str!(\"fixtures/a.svg\");\n    assert_eq!(s.len(), 4);\n}\n";
        assert_eq!(hits(data), []);
    }

    #[test]
    fn allow_comments_need_the_rule_and_a_reason() {
        let src = "#[test]\nfn t() {\n    // test-lint: allow sleep the file clock has a 2 ms step\n    thread::sleep(D);\n    thread::sleep(D); // test-lint: allow sleep same\n    assert_eq!(f(), 1);\n    thread::sleep(D); // test-lint: allow sleep\n    thread::sleep(D); // test-lint: allow early-return wrong rule\n}\n// test-lint: allow no-assertion a smoke test of the panic-free reader\n#[test]\nfn u() {\n    let _ = read(b\"junk\");\n}\n";
        assert_eq!(hits(src), [(7, "sleep"), (8, "sleep")], "an allow covers its own line and the next, and needs a reason");
        let strings = "#[test]\nfn t() {\n    let s = \"test-lint: allow sleep in a string\"; thread::sleep(D);\n    let r = r#\"test-lint: allow sleep raw\"#; thread::sleep(D);\n    /* test-lint: allow sleep a block comment */ thread::sleep(D);\n    assert_eq!(s, r);\n}\n";
        assert_eq!(hits(strings), [(3, "sleep"), (4, "sleep")], "a marker in a literal is not an exemption");
    }

    #[test]
    fn comments_and_strings_are_not_code() {
        let src = "#[test]\nfn t() {\n    // assert!(x.iter().all(|y| y))\n    let s = \"thread::sleep(d); #[ignore]\";\n    let r = r#\"env::var(\"NOPE\")\"#;\n    let c = '\"';\n    assert_eq!(s, r);\n}\n";
        assert_eq!(hits(src), []);
    }

    #[test]
    fn tests_are_found_by_their_attributes() {
        let src = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn a() {}\n    #[test_case(1)]\n    fn b(n: u8) {}\n    proptest! {\n        #[test]\n        fn c(x in 0..9u8) {}\n    }\n    #[test]\n    fn d() -> Result<(), String> { Ok(()) }\n    fn not_a_test() {}\n}\n";
        let names: Vec<String> = tests_in(&mask(src)).into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
    }

    #[test]
    fn changed_lines_come_from_the_new_side_of_each_hunk() {
        let diff = "diff --git a/crates/x/src/a.rs b/crates/x/src/a.rs\nindex 1..2 100644\n--- a/crates/x/src/a.rs\n+++ b/crates/x/src/a.rs\n@@ -3,0 +4,2 @@ fn f() {\n+a\n+b\n@@ -10 +12 @@\n-c\n+d\n@@ -20,2 +21,0 @@\n-e\ndiff --git a/crates/x/src/n.rs b/crates/x/src/n.rs\nnew file mode 100644\n--- /dev/null\n+++ b/crates/x/src/n.rs\n@@ -0,0 +1,3 @@\n";
        let got = parse_diff(diff, &|_, _| false);
        assert_eq!(got.len(), 2);
        assert_eq!(got["crates/x/src/a.rs"], Some([4, 5, 12, 21, 22].into_iter().collect()));
        assert_eq!(got["crates/x/src/n.rs"], None);
    }

    #[test]
    fn deleting_the_first_attribute_changes_the_remaining_test() {
        let path = "crates/x/src/tests.rs";
        for (prefix, anchor) in [("", 0), ("fn before() {}\n", 1)] {
            let src = format!("{prefix}#[test]\nfn t() {{}}\n#[test]\nfn other() {{}}\n");
            let before = src.replacen("#[test]", "#[should_panic]\n#[test]", 1);
            assert!(lint_file(path, &before, &ctx()).iter().all(|h| h.test != "t"), "the attribute prevents the finding");
            let found = lint_file(path, &src, &ctx());
            assert_eq!(found.len(), 2);
            let old = anchor + 1;
            let diff = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -{old} +{anchor},0 @@\n-#[should_panic]\n");
            let changed = parse_diff(&diff, &|_, _| false);
            let expected = if anchor == 0 { vec![1] } else { vec![anchor, anchor + 1] };
            assert_eq!(changed[path], Some(expected.into_iter().collect()));
            assert_eq!(found[0].rule, Rule::NoAssertion);
            assert_eq!(found[0].test, "t");
            assert!(touches(&found[0], changed[path].as_ref()), "the deletion changes the remaining test");
            assert!(!touches(&found[1], changed[path].as_ref()), "the following test is unchanged");
        }
    }

    #[test]
    fn only_hits_on_changed_lines_count() {
        let src = "#[test]\nfn old() {\n    f();\n}\n#[test]\nfn new() {\n    g();\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        assert_eq!(found.len(), 2);
        let changed: BTreeSet<usize> = [7].into_iter().collect();
        let counted: Vec<&str> = found.iter().filter(|h| touches(h, Some(&changed))).map(|h| h.test.as_str()).collect();
        assert_eq!(counted, ["new"]);
        assert_eq!(found.iter().filter(|h| touches(h, None)).count(), 2);
        assert_eq!(found.iter().filter(|h| touches(h, Some(&BTreeSet::new()))).count(), 0);
    }

    #[test]
    fn every_rule_fails_the_check() {
        let ios = "#[cfg(target_os = \"ios\")]\n#[test]\nfn ios() {\n    assert_eq!(f(), 1);\n}\n";
        assert!(finish(&lint_file("crates/x/src/tests.rs", ios, &ctx()), 0, 1, "base").is_err(), "never-run fails the check");
        let weak = "#[test]\nfn weak() {\n    assert!(f().is_ok());\n}\n";
        let unguarded = "#[test]\nfn all() {\n    assert!(f().iter().all(|x| valid(x)));\n}\n";
        let skipped = "#[test]\n#[ignore]\nfn skipped() {\n    assert_eq!(f(), 1);\n}\n";
        let silent = "#[test]\nfn silent() {\n    f();\n}\n";
        let hits_of = |src: &str| lint_file("crates/x/src/tests.rs", src, &ctx());
        assert!(finish(&hits_of(unguarded), 0, 1, "base").is_err(), "all-unguarded fails the check");
        assert!(finish(&hits_of(weak), 0, 1, "base").is_err(), "only-weak fails the check");
        assert!(finish(&hits_of(silent), 0, 1, "base").is_err(), "no-assertion fails the check");
        let all = hits_of(&format!("{weak}{unguarded}{skipped}{silent}"));
        assert_eq!(all.len(), 4);
        let Err(message) = finish(&all, 0, 1, "base") else { panic!("the hits fail the check") };
        assert!(message.starts_with("4 test-lint hit(s)"), "{message}");
        for listed in ["[only-weak] `weak`", "[all-unguarded] `all`", "[ignore-without-reason] `skipped`", "[no-assertion] `silent`"] {
            assert!(message.contains(listed), "{listed} in {message}");
        }
        let allowed = "#[test]\n// test-lint: allow only-weak the value is random\nfn weak() {\n    assert!(f().is_ok());\n}\n";
        assert_eq!(finish(&hits_of(allowed), 0, 1, "base"), Ok(()), "an allow with a reason exempts the test");
        assert_eq!(finish(&[], 3, 1, "base"), Ok(()));
    }

    #[test]
    fn options_reject_unknown_and_repeated_arguments() {
        assert_eq!(Options::parse(&[]), Ok(Options::default()));
        assert_eq!(Options::parse(&["--base", "abc"]), Ok(Options { all: false, base: Some("abc".into()) }));
        assert_eq!(Options::parse(&["--all"]), Ok(Options { all: true, base: None }));
        for bad in [&["--base"][..], &["--base", "--all"], &["--all", "--all"], &["--fix"], &["--all", "--base", "x"]] {
            assert!(Options::parse(bad).unwrap_err().starts_with("test-lint:"), "{bad:?}");
        }
    }

    #[test]
    fn workflow_variables_count_as_set() {
        let names: Vec<String> = upper_words("env:\n  AFFINITY_CORPUS_REQUIRED: 1\n  run: X=1 cargo test # A\n").collect();
        assert_eq!(names, ["AFFINITY_CORPUS_REQUIRED", "X"]);
        assert!(set_by_system("CARGO_MANIFEST_DIR") && set_by_system("HOME") && !set_by_system("MY_SAMPLES"));
    }

    #[test]
    fn workflow_mapping_keys_count_without_reads_or_comments() {
        let assigned: Vec<String> = upper_words("env:\n  MY_SAMPLES: fixtures\n  - OTHER_SAMPLES: fixtures\n  EMPTY_SAMPLES:\n").collect();
        assert_eq!(assigned, ["MY_SAMPLES", "OTHER_SAMPLES", "EMPTY_SAMPLES"]);
        let reads = "# MY_SAMPLES: fixtures\nif: env.MY_SAMPLES != ''\nrun: echo $OTHER_SAMPLES ${EMPTY_SAMPLES}\nvalue: ${{ env.MY_SAMPLES }}\n";
        assert_eq!(upper_words(reads).collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[test]
    fn workflow_script_assignments_count_without_reads_or_comments() {
        for assignment in [
            "  MY_SAMPLES=value",
            "  export MY_SAMPLES=value",
            "  run: MY_SAMPLES=value cargo test",
            "  echo \"MY_SAMPLES=value\" >> \"$GITHUB_ENV\"",
            "  echo 'MY_SAMPLES=value' >> \"$GITHUB_ENV\"",
            "  echo \"MY_SAMPLES=fixtures\" | tee -a \"$GITHUB_ENV\"",
            "  MY_SAMPLES=value # OTHER_SAMPLES=value",
            "  MY_SAMPLES=\"#value\"",
            "  MY_SAMPLES=",
            "  - MY_SAMPLES=value",
        ] {
            assert_eq!(upper_words(assignment).collect::<Vec<_>>(), ["MY_SAMPLES"], "{assignment}");
            let commented = format!("# {assignment}");
            assert_eq!(upper_words(&commented).collect::<Vec<_>>(), Vec::<String>::new(), "{commented}");
        }
        let reads = "env.MY_SAMPLES=value\n${{ env.MY_SAMPLES }}\n$MY_SAMPLES\n${MY_SAMPLES}\nMY_SAMPLES==value\n";
        assert_eq!(upper_words(reads).collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[test]
    fn powershell_environment_file_writes_set_workflow_variables() {
        for line in [
            "  echo \"MY_SAMPLES=fixtures\" >> $env:GITHUB_ENV",
            "  echo \"MY_SAMPLES=fixtures\" >> \"$env:GITHUB_ENV\"",
            "  echo \"MY_SAMPLES=fixtures\" >> ${env:GITHUB_ENV}",
            "  echo \"MY_SAMPLES=fixtures\" >> \"${env:GITHUB_ENV}\"",
            "  \"MY_SAMPLES=fixtures\" | Out-File -FilePath $env:GITHUB_ENV -Append",
            "  echo \"MY_SAMPLES=fixtures\" | Out-File -Append -FilePath \"$env:GITHUB_ENV\"",
            "  Add-Content -Path $env:GITHUB_ENV -Value \"MY_SAMPLES=fixtures\"",
            "  \"MY_SAMPLES=fixtures\" | Add-Content -Path ${env:GITHUB_ENV}",
            "  \"MY_SAMPLES=fixtures\" | out-file -filepath $env:GITHUB_ENV -append",
            "  \"MY_SAMPLES=fixtures\" | OUT-FILE -FILEPATH $env:GITHUB_ENV -APPEND",
            "  add-content -path $env:GITHUB_ENV -value \"MY_SAMPLES=fixtures\"",
            "  AdD-CoNtEnT -pAtH $env:GITHUB_ENV -vAlUe \"MY_SAMPLES=fixtures\"",
        ] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
    }

    #[test]
    fn a_comment_in_a_decoded_run_script_ends_at_its_line_break() {
        for line in
            ["run: \"echo starting # setup\\nexport MY_SAMPLES=fixtures\\ncargo test\"", "run: \"echo starting\\nMY_SAMPLES=fixtures cargo test\""]
        {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
        let quoted = "run: \"export msg=\\\"hello\\n# world\\\"\\nMY_SAMPLES=fixtures cargo test\"";
        assert_eq!(upper_words(quoted).collect::<Vec<_>>(), ["MY_SAMPLES"], "a `#` inside a quoted value that spans lines");
        let commented = "run: \"echo starting # MY_SAMPLES=fixtures\\ncargo test\"";
        assert_eq!(upper_words(commented).collect::<Vec<_>>(), Vec::<String>::new());
        let continued = "run: \"echo \\\\\\nMY_SAMPLES=fixtures\"";
        assert_eq!(upper_words(continued).collect::<Vec<_>>(), Vec::<String>::new(), "a continued `echo` prints the text");
    }

    #[test]
    fn quoted_yaml_scalars_are_decoded_before_shell_assignments() {
        for line in [
            "run: 'export MY_SAMPLES=fixtures; cargo test'",
            "- run: \"export MY_SAMPLES=fixtures; cargo test\"",
            "run: 'export MY_SAMPLES=fixtures; echo ''done'''",
            "run: \"export MY_SAMPLES=fixtures; echo \\\"done\\\"\"",
        ] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
        for line in [
            "run: 'message=\"MY_SAMPLES=fixtures\"'",
            "run: \"message=\\\"MY_SAMPLES=fixtures\\\"\"",
            "name: 'Test with MY_SAMPLES=fixtures'",
            "- name: \"Test with MY_SAMPLES=fixtures\"",
        ] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
    }

    #[test]
    fn workflow_mentions_do_not_suppress_unset_gates() {
        let src = "#[test]\nfn t() {\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(f(dir), 3);\n}\n";
        for workflow in ["if: env.MY_SAMPLES != ''", "run: echo $MY_SAMPLES", "# MY_SAMPLES=value"] {
            let ctx = Ctx { ci_env: upper_words(workflow).collect(), ..Ctx::default() };
            assert_eq!(hits_in("crates/x/src/tests.rs", src, &ctx), [(3, "env-gate-unset")], "{workflow}");
        }
        for workflow in ["env:\n  MY_SAMPLES: fixtures", "run: |\n  export MY_SAMPLES=fixtures", "with:\n  env: |\n    MY_SAMPLES=fixtures"] {
            let ctx = Ctx { ci_env: upper_words(workflow).collect(), ..Ctx::default() };
            assert_eq!(hits_in("crates/x/src/tests.rs", src, &ctx), [], "{workflow}");
        }
    }

    #[test]
    fn printed_workflow_assignments_do_not_count() {
        for line in
            ["run: echo \"MY_SAMPLES=fixtures\"", "  echo MY_SAMPLES=fixtures", "  printf 'MY_SAMPLES=x\\n'", "  true && echo \"MY_SAMPLES=x\""]
        {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
        for line in [
            "  echo hi; MY_SAMPLES=x cargo test",
            "  printf 'MY_SAMPLES=x\\n' >> \"$GITHUB_ENV\"",
            "  printf '%s; ' x; MY_SAMPLES=x cargo test",
            "  { echo MY_SAMPLES=x; echo OTHER=1; } >> \"$GITHUB_ENV\"",
        ] {
            assert!(upper_words(line).any(|name| name == "MY_SAMPLES"), "{line}");
        }
        for line in [
            "  printf '%s; ' MY_SAMPLES=fixtures",
            "  printf \"%s | \" MY_SAMPLES=fixtures",
            "run: \"echo MY_SAMPLES=fixtures\\necho OTHER=1 >> \\\"$GITHUB_ENV\\\"\"",
            "  echo MY_SAMPLES=fixtures; echo OTHER=1 >> \"$GITHUB_ENV\"",
        ] {
            assert!(!upper_words(line).any(|name| name == "MY_SAMPLES"), "{line}");
        }
    }

    #[test]
    fn quoted_search_patterns_set_no_workflow_variable() {
        for line in ["  grep \"MY_SAMPLES=fixtures\" settings.txt", "run: grep 'MY_SAMPLES=fixtures' settings.txt; export OTHER=1"] {
            assert!(!upper_words(line).any(|name| name == "MY_SAMPLES"), "{line}");
        }
    }

    #[test]
    fn a_hash_inside_a_shell_word_starts_no_comment() {
        for line in ["run: \"export note=one#two; MY_SAMPLES=fixtures cargo test\"", "run: export note=one#two; MY_SAMPLES=fixtures cargo test"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
        for line in ["run: \"export note=one #MY_SAMPLES=fixtures\"", "run: export note=one;#MY_SAMPLES=fixtures"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
    }

    #[test]
    fn printed_assignments_are_found_past_quoted_separators() {
        for line in ["  printf '%s;' 'MY_SAMPLES=fixtures'", "  echo 'a|b' \"MY_SAMPLES=fixtures\"", "  echo \"a && b\" MY_SAMPLES=x"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
        assert_eq!(upper_words("  printf '%s;' 'MY_SAMPLES=fixtures' >> \"$GITHUB_ENV\"").collect::<Vec<_>>(), ["MY_SAMPLES"]);
    }

    #[test]
    fn only_a_redirect_or_tee_to_the_environment_file_writes_it() {
        for line in ["  echo \"MY_SAMPLES=fixtures\" \"GITHUB_ENV\"", "  echo MY_SAMPLES=x GITHUB_ENV", "  echo MY_SAMPLES=x | grep GITHUB_ENV"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
        for line in ["  echo MY_SAMPLES=x >>\"${GITHUB_ENV}\"", "  echo MY_SAMPLES=x | tee \"$GITHUB_ENV\""] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
    }

    #[test]
    fn split_args_counts_shifts_inside_const_arguments_apart() {
        let m = b"N::<{1<<2}>, b";
        assert_eq!(split_args(m, 0, m.len()), [(0, 11), (12, 14)]);
        let m = b"f::<A, B>(x), (y < z, w)";
        assert_eq!(split_args(m, 0, m.len()), [(0, 12), (13, 24)]);
    }

    #[test]
    fn a_cast_of_a_parenthesized_operand_is_a_primitive_value() {
        assert_eq!(norm_values(b"(Kind::A) as u8 + 1"), "[(Kind::A)][0]+1");
        assert_eq!(norm_values(b"x.f() as u8"), "[x.f()][0]");
        assert_eq!(norm_values(b"alias"), "alias");
    }

    #[test]
    fn a_grouped_argument_passes_the_mutable_reference_on() {
        let body = "let xs = &mut v; reset((xs));";
        assert!(may_shrink(body.as_bytes(), b"xs", body.find(';').unwrap_or(0) + 1));
        let read = "let xs = &mut v; let n = (xs).len();";
        assert!(!may_shrink(read.as_bytes(), b"xs", read.find(';').unwrap_or(0) + 1));
    }

    #[test]
    fn a_future_made_and_dropped_runs_no_assertion() {
        let made = "#[test]\nfn t() {\n    let run = async || { assert_eq!(f(), 1); };\n    let _future = run();\n}\n";
        assert_eq!(hits(made), [(2, "no-assertion")], "a future bound to a name never used");
        assert_eq!(hits(&made.replace("let _future = run();", "let _ = run();")), [(2, "no-assertion")], "a future bound to `_`");
        assert_eq!(hits(&made.replace("let _future = run();", "run();")), [(2, "no-assertion")], "a future made as a statement");
        assert_eq!(hits(&made.replace("let _future = run();", "run().await;")), [], "an awaited future");
        assert_eq!(hits(&made.replace("let _future = run();", "block_on(run());")), [], "a future passed on");
        assert_eq!(hits(&made.replace("let _future = run();", "let future = run();\n    block_on(future);")), [], "a bound future passed on");
    }

    #[test]
    fn a_length_saved_from_a_block_is_not_a_known_count() {
        let src = "#[test]\nfn t() {\n    let xs = f();\n    let len = { let n = xs.len(); xs.clear(); n }; assert_eq!(len, 3);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), [(5, "all-unguarded")]);
    }

    #[test]
    fn an_indexed_item_guards_only_until_the_collection_shrinks() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    let _item = xs[1];\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        let cleared = src.replace("    assert!(xs", "    xs.clear();\n    assert!(xs");
        assert_eq!(hits(&cleared), [(6, "all-unguarded")]);
        let after = src.replace("> 0));\n", "> 0));\n    xs.clear();\n");
        assert_eq!(hits(&after), [], "a collection cleared after the assertion the access guards");
        let lent = "#[test]\nfn t() {\n    let xs = &mut items();\n    let _item = xs[1];\n    std::mem::take(xs);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(lent), [(6, "all-unguarded")], "a mutable reference passed on after the access");
    }

    #[test]
    fn a_grouped_saved_length_still_names_its_collection() {
        let src =
            "#[test]\nfn t() {\n    let xs = f();\n    let len = (xs.len());\n    assert_eq!(len, 3);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        assert_eq!(hits(&src.replace("(xs.len())", "((xs).len())")), []);
    }

    #[test]
    fn quoted_redirects_and_nested_keywords_are_not_what_they_look_like() {
        assert_eq!(upper_words("  echo MY_SAMPLES=x \">$GITHUB_ENV\"").collect::<Vec<_>>(), Vec::<String>::new());
        assert_eq!(upper_words("  echo MY_SAMPLES=x >| \"$GITHUB_ENV\"").collect::<Vec<_>>(), ["MY_SAMPLES"]);
        let body = b"for n in results().filter(|n| if ready() { *n > 0 } else { false }) { use_it(n) }";
        let before = body.windows(6).position(|w| w == b"use_it").unwrap_or(0);
        assert_eq!(for_binding(body, "n", before), Some(0));
    }

    #[test]
    fn a_cast_selector_changed_after_the_snapshot() {
        let local = "#[test]\nfn t() {\n    let mut i = 1;\n    let got: Vec<u32> = r.items(i as usize).iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(i as usize).iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(local), [], "an unchanged cast selector");
        let changed = local.replace("    assert!(r.items", "    i = 0;\n    assert!(r.items");
        assert_eq!(hits(&changed), [(7, "all-unguarded")], "a cast selector changed after the snapshot");
        let grouped = local.replace("i as usize", "(i) as usize");
        assert_eq!(hits(&grouped), [], "an unchanged grouped cast selector");
        assert_eq!(hits(&grouped.replace("    assert!(r.items", "    i = 0;\n    assert!(r.items")), [(7, "all-unguarded")]);
    }

    #[test]
    fn a_loop_body_follows_the_branches_of_an_if_iterator() {
        let body = b"for n in if flag() { a } else { b } { use_it(n) }";
        let before = body.windows(6).position(|w| w == b"use_it").unwrap_or(0);
        assert_eq!(for_binding(body, "n", before), Some(0));
        let inner = body.windows(3).position(|w| w == b"{ a").unwrap_or(0) + 2;
        assert_eq!(for_binding(body, "n", inner), None);
    }

    #[test]
    fn only_the_printing_pipeline_writes_the_environment_file() {
        let script = "run: \"echo \\\"MY_SAMPLES=fixtures\\\"\\necho \\\"OTHER=x\\\" >> \\\"$GITHUB_ENV\\\"\"";
        assert_eq!(upper_words(script).collect::<Vec<_>>(), ["OTHER"]);
        for line in [
            "  echo \"MY_SAMPLES=fixtures\" | tee -a \"$GITHUB_ENV\"",
            "  echo \"MY_SAMPLES=fixtures\" 2>&1 >> \"$GITHUB_ENV\"",
            "  true; echo \"MY_SAMPLES=fixtures\" >> \"$GITHUB_ENV\"",
        ] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
        assert_eq!(upper_words("  echo \"MY_SAMPLES=fixtures\"; echo x >> \"$GITHUB_ENV\"").collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[test]
    fn a_hash_inside_a_word_does_not_start_a_comment() {
        for line in ["run: \"echo build#1; export MY_SAMPLES=fixtures; cargo test\"", "run: echo build#1; export MY_SAMPLES=fixtures"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
        for line in ["run: \"echo build # MY_SAMPLES=fixtures\"", "run: echo build # MY_SAMPLES=fixtures", "run: \"true;# MY_SAMPLES=fixtures\""] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
    }

    #[test]
    fn quoted_assignment_command_arguments_set_workflow_variables() {
        for line in [
            "run: export \"MY_SAMPLES=fixtures\"",
            "run: export 'MY_SAMPLES=fixtures'",
            "run: env \"MY_SAMPLES=fixtures\" cargo test",
            "run: declare -x \"MY_SAMPLES=x\"",
            "run: typeset -x \"MY_SAMPLES=x\"",
            "run: local \"MY_SAMPLES=fixtures\"",
            "run: readonly 'MY_SAMPLES=fixtures'",
            "run: true; export \"MY_SAMPLES=fixtures\"",
            "run: if true; then export \"MY_SAMPLES=fixtures\"; fi",
            "run: while c; do env \"MY_SAMPLES=x\" cmd; done",
            "run: ! command env \"MY_SAMPLES=x\" cmd",
            "run: true && env \"MY_SAMPLES=fixtures\" cargo test",
            "run: true | env \"MY_SAMPLES=fixtures\" cargo test",
            "run: export OTHER='a;b&c|d' \"MY_SAMPLES=fixtures\"",
            "run: 'export \"MY_SAMPLES=fixtures\"'",
            "- run: \"export 'MY_SAMPLES=fixtures'\"",
        ] {
            assert!(upper_words(line).any(|name| name == "MY_SAMPLES"), "{line}");
        }
    }

    #[test]
    fn patch_labels_are_decoded_before_filtering() {
        let diff = "diff --git a/crates/x/tests/two words.rs b/crates/x/tests/two words.rs\n--- a/crates/x/tests/two words.rs\t\n+++ b/crates/x/tests/two words.rs\t\n@@ -1 +1 @@\n-a\n+b\ndiff --git \"a/crates/x/tests/q\\\"t.rs\" \"b/crates/x/tests/q\\\"t.rs\"\n--- \"a/crates/x/tests/q\\\"t.rs\"\n+++ \"b/crates/x/tests/q\\\"t.rs\"\n@@ -2 +2 @@\n-a\n+b\ndiff --git \"a/crates/x/tests/caf\\303\\251.rs\" \"b/crates/x/tests/caf\\303\\251.rs\"\n--- \"a/crates/x/tests/caf\\303\\251.rs\"\n+++ \"b/crates/x/tests/caf\\303\\251.rs\"\n@@ -3 +3 @@\n-a\n+b\n";
        let got = parse_diff(diff, &|_, _| false);
        assert_eq!(got.get("crates/x/tests/two words.rs"), Some(&Some([1].into_iter().collect())), "{got:?}");
        assert_eq!(got.get("crates/x/tests/q\"t.rs"), Some(&Some([2].into_iter().collect())), "{got:?}");
        assert_eq!(got.get("crates/x/tests/caf\u{e9}.rs"), Some(&Some([3].into_iter().collect())), "{got:?}");
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got.keys().all(|p| is_scanned(p)), "{got:?}");
    }

    #[test]
    fn test_case_arguments_and_inner_attributes_do_not_hide_tests() {
        let cases = "#[test_case(1; \"one\")]\n#[test_case(2; \"two\")]\nfn t(n: u8) {}\n";
        assert_eq!(hits(cases), [(3, "no-assertion")]);
        let inner = "#![allow(dead_code)]\n\n#[should_panic]\n#[test]\nfn t() {\n    f();\n}\n#[test]\nfn u() {\n    g();\n}\n";
        let found = lint_file("crates/x/src/tests.rs", &inner.replace("#[should_panic]\n", ""), &ctx());
        assert_eq!(found.iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(3, 6), (7, 10)], "{found:?}");
        assert_eq!(hits(inner), [(9, "no-assertion")], "#[should_panic] before #[test] still belongs to the test");
    }

    #[test]
    fn signature_delimiters_do_not_hide_test_bodies() {
        let array = "#[test_case([1, 2])]\nfn t(xs: [u8; 2]) {}\n";
        assert_eq!(hits(array), [(2, "no-assertion")], "array parameter");
        let result = "#[test]\nfn t() -> Result<[u8; 2], ()> {\n    Ok([1, 2])\n}\n";
        assert_eq!(hits(result), [(2, "no-assertion")], "array type in generic arguments");
        let array_result = "#[test]\nfn t() -> [u8; 2] {\n    [1, 2]\n}\n";
        assert_eq!(hits(array_result), [(2, "no-assertion")], "array return type");
        let braced = "#[test]\nfn t() -> Foo<{ assert!(true); 2 }> {}\n";
        assert_eq!(hits(braced), [(2, "no-assertion")], "braced const argument");
        let arrow = "#[test]\nfn t<F: Fn() -> u8>() {}\n";
        assert_eq!(hits(arrow), [(2, "no-assertion")], "arrow inside generics");
    }

    #[test]
    fn helpers_with_a_shared_name_count_only_when_each_asserts() {
        let src = "mod a {\n    pub fn exercise() { assert_eq!(f(), 1); }\n}\nmod b {\n    pub fn exercise() { f(); }\n}\n#[test]\nfn t() {\n    b::exercise();\n}\n";
        let helpers = asserting_helpers(&[("crates/x/tests/it.rs".to_owned(), src.to_owned())]);
        assert!(!helpers["crates/x"].contains("exercise"), "{helpers:?}");
        assert_eq!(hits_in("crates/x/tests/it.rs", src, &Ctx { helpers, ..Ctx::default() }), [(8, "no-assertion")]);
        let both = src.replace("{ f(); }", "{ assert!(f()); }");
        let helpers = asserting_helpers(&[("crates/x/tests/it.rs".to_owned(), both.clone())]);
        assert_eq!(hits_in("crates/x/tests/it.rs", &both, &Ctx { helpers, ..Ctx::default() }), []);
    }

    #[test]
    fn a_changed_collection_loses_its_equality_guard() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    assert_eq!(xs, vec![1]);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        for change in ["xs.clear();", "xs.retain(|x| *x > 5);", "xs = vec![];"] {
            let changed = src.replace("\n    assert!", &format!("\n    {change}\n    assert!"));
            assert_eq!(hits(&changed), [(6, "all-unguarded")], "{change}");
        }
    }

    #[test]
    fn stream_redirection_to_any_target_is_configuration() {
        let bad = "#[test]\nfn t() {\n    let status = Command::new(bin()).stdout(file).stderr(log.try_clone().unwrap()).status().unwrap();\n    assert!(status.success());\n}\n";
        assert_eq!(hits(bad), [(2, "exit-status-only")]);
        let good = bad.replace("    assert!", "    assert_eq!(fs::read(path).unwrap(), b\"ok\");\n    assert!");
        assert_eq!(hits(&good), []);
    }

    #[test]
    fn async_blocks_end_their_own_returns() {
        let src = "#[test]\nfn t() {\n    block_on(async { if missing() { return; } work().await; });\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(src), []);
        assert_eq!(hits(&src.replace("async {", "async move {")), []);
        let own = "#[tokio::test]\nasync fn t() {\n    if missing() { return; }\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(own), [(3, "early-return")], "a return from the test's own body");
    }

    #[test]
    fn env_setters_in_literals_do_not_count_and_spans_reach_the_name() {
        let src = "#[test]\nfn t() {\n    let _example = r#\"cmd.env(\"MY_SAMPLES\", dir)\"#;\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(f(dir), 3);\n}\n";
        assert_eq!(hits(src), [(4, "env-gate-unset")]);
        let constant = "const X: &str = r#\"= \"MY_SAMPLES\";\"#;\n#[test]\nfn t() {\n    let dir = std::env::var(\"MY_SAMPLES\");\n    assert_eq!(f(dir), 3);\n}\n";
        assert_eq!(hits(constant), [(4, "env-gate-unset")]);
        let multiline = "#[test]\nfn t() {\n    let dir = std::env::var(\n        \"MY_SAMPLES\",\n    );\n    assert_eq!(f(dir), 3);\n}\n";
        let found = lint_file("crates/x/src/tests.rs", multiline, &ctx());
        assert_eq!(found.iter().map(|h| (h.rule, h.line, h.first, h.last)).collect::<Vec<_>>(), [(Rule::EnvGateUnset, 3, 3, 4)]);
        assert!(touches(&found[0], Some(&[4].into_iter().collect())), "a change to the name alone");
    }

    #[test]
    fn sleep_in_a_condition_poll_or_a_spawned_release_is_not_reported() {
        let polls = [
            "fn wait(r: &R, back_off: bool) {\n    while !r.load(SeqCst) {\n        if back_off {\n            thread::sleep(D);\n        }\n    }\n}\n",
            "fn wait(r: &R) {\n    loop {\n        match r.state() {\n            S::Done => break,\n            _ => {\n                thread::sleep(D);\n            }\n        }\n    }\n}\n",
            "fn wait(s: &S) -> P {\n    loop {\n        let p = s.progress();\n        if p.done || Instant::now() > until {\n            return p;\n        }\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(g: &G) {\n    while !g.0.load(SeqCst) {\n        std::thread::sleep(Duration::from_millis(1));\n    }\n}\n",
            "fn wait(t: &mut T) {\n    while t.waiting() {\n        thread::sleep(D);\n        t.poll();\n    }\n}\n",
            "fn wait(s: &S) {\n    while s.execute(\"a\", &json!({})).unwrap()[\"n\"] != 1 && Instant::now() < until {\n        thread::sleep(D);\n    }\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(move || {\n        std::thread::sleep(Duration::from_secs(10));\n        gate.open();\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait(r: &R) {\n    while { r.load(SeqCst) } {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(r: &R) {\n    m! { r }\n    while !r.load(SeqCst) {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(r: &R) {\n    'outer: while !r.load(SeqCst) {\n        thread::sleep(D);\n    }\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(move || -> () {\n        std::thread::sleep(D);\n        gate.open();\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait() -> P {\n    let p = loop {\n        let p = progress();\n        if p.done {\n            break p;\n        }\n        std::thread::sleep(D);\n    };\n    p\n}\n",
            "#[test]\nfn t() {\n    ::std::thread::spawn(move || {\n        std::thread::sleep(D);\n        release();\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait() {\n    while ScheduleDuration::new().pending {\n        thread::sleep(D);\n    }\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(|| std::thread::sleep(D));\n    assert_eq!(f(), 1);\n}\n",
            "use std::thread::{self, spawn};\n#[test]\nfn t() {\n    spawn(|| {\n        thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait() {\n    while !ready({ let key = 1; key }) {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(pending: bool) {\n    while pending || { ready() } {\n        thread::sleep(D);\n    }\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(|| {\n        let () = {\n            std::thread::sleep(D);\n        };\n    });\n    assert_eq!(f(), 1);\n}\n",
            "use std::thread;\n#[test]\nfn t() {\n    thread::spawn(|| {\n        thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "use std::{thread, time::Duration};\n#[test]\nfn t() {\n    thread::spawn(|| {\n        thread::sleep(Duration::ZERO);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait(q: &Q) {\n    while q.len() < 3 {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(q: &Q) {\n    while 0 < { q.len() } {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(q: &Q) {\n    while 3 > { q.len() } {\n        thread::sleep(D);\n    }\n}\n",
        ];
        for src in polls {
            assert_eq!(hits(src), [], "{src}");
        }
        let timed = [
            "fn wait() {\n    for _ in 0..3 {\n        if ready() {\n            thread::sleep(D);\n        }\n    }\n}\n",
            "fn start() -> JoinHandle<()> {\n    return std::thread::spawn(move || {\n        std::thread::sleep(D);\n    });\n}\n",
            "fn start() -> JoinHandle<()> {\n    return ::std::thread::spawn(move || {\n        std::thread::sleep(D);\n    });\n}\n",
            "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed() < D {\n        fn unused() {}\n        thread::sleep(D);\n    }\n}\n",
            "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed() < Duration::from_millis(50) {\n        thread::sleep(Duration::from_millis(5));\n    }\n}\n",
            "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed().as_millis() < 50 {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed() < Duration::new(1, 0) {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait() {\n    let mut n = 0;\n    loop {\n        thread::sleep(D);\n        n += 1;\n        if n == 3 {\n            break;\n        }\n    }\n}\n",
            "fn wait(g: &G) {\n    if g.ready() {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait() {\n    let t0 = Instant::now();\n    loop {\n        thread::sleep(D);\n        println!(\"{:?}\", t0.elapsed());\n        if t0.elapsed() > D {\n            break;\n        }\n    }\n}\n",
            "#[test]\nfn t() {\n    let h = run(move || {\n        thread::sleep(D);\n    });\n    assert_eq!(h, 1);\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(move || {\n        std::thread::sleep(D);\n    })\n    .join()\n    .unwrap();\n    assert_eq!(f(), 1);\n}\n",
            "#[test]\nfn t() {\n    handles.push(std::thread::spawn(move || {\n        std::thread::sleep(D);\n    }));\n    assert_eq!(f(), 1);\n}\n",
            "#[test]\nfn t() {\n    let release = std::thread::spawn(move || {\n        std::thread::sleep(D);\n        gate.open();\n    });\n    assert_eq!(f(), 1);\n    release.join().unwrap();\n}\n",
            "fn spawn(f: impl FnOnce()) {\n    f();\n}\n#[test]\nfn t() {\n    spawn(|| {\n        thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "fn wait(t0: Instant) {\n    while t0.elapsed() < Duration::new(1, 0) {\n        let new = t0.elapsed();\n        thread::sleep(D);\n    }\n}\n",
            "fn wait() {\n    let mut n = 0;\n    while n < 3 {\n        thread::sleep(delay());\n        n += 1;\n    }\n}\n",
            "fn wait(t0: Instant) {\n    while t0.elapsed().checked_sub(Duration::ZERO).unwrap() < D {\n        thread::sleep(D);\n    }\n}\n",
            "fn wait(t0: Instant) {\n    while t0.elapsed() < D {\n        let _ = stringify!(probe());\n        std::thread::sleep(D);\n    }\n}\n",
            "#[test]\nfn t() {\n    while !ready() {\n        std::thread::spawn(|| std::thread::sleep(D)).join().unwrap();\n    }\n    assert_eq!(f(), 1);\n}\n",
            "fn wait() -> u8 {\n    let mut n = 0;\n    let r = loop {\n        n += 1;\n        if n == 3 {\n            break n;\n        }\n        thread::sleep(D);\n    };\n    r\n}\n",
            "fn wait() {\n    let attempts = [0, 1, 2];\n    let mut n = 0;\n    while n < attempts.len() {\n        thread::sleep(D);\n        n += 1;\n    }\n}\n",
            "use std::thread::spawn as spawn_thread;\nfn spawn(f: impl FnOnce()) {\n    f();\n}\n#[test]\nfn t() {\n    spawn(|| {\n        std::thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "mod thread {\n    pub fn spawn(f: impl FnOnce()) {\n        f();\n    }\n}\n#[test]\nfn t() {\n    thread::spawn(|| {\n        std::thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "#[test]\nfn t() {\n    let h = std::thread::spawn(|| {\n        let () = {\n            std::thread::sleep(D);\n        };\n    });\n    h.join().unwrap();\n}\n",
            "fn wait(r: &R) {\n    while !r.load(SeqCst) {\n        let x = {\n            thread::sleep(D);\n            1\n        };\n    }\n}\n",
            "fn wait() {\n    let attempts = [0, 1, 2];\n    let mut n = 0;\n    while n < attempts.len() {\n        thread::sleep(D);\n        n = n + 1;\n    }\n}\n",
            "#[test]\nfn t() {\n    std::thread::spawn(prepare(|| {\n        std::thread::sleep(D);\n    }));\n    assert_eq!(f(), 1);\n}\n",
            "fn wait(t0: Instant) {\n    while t0.elapsed() < D {\n        println!(\"{}\", 1u8.to_string());\n        thread::sleep(D);\n    }\n}\n",
            "use crate::thread::spawn;\n#[test]\nfn t() {\n    spawn(|| {\n        std::thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
            "use std::thread::{self as worker};\nmod thread {\n    pub fn spawn(f: impl FnOnce()) {\n        f();\n    }\n}\n#[test]\nfn t() {\n    thread::spawn(|| {\n        std::thread::sleep(D);\n    });\n    assert_eq!(f(), 1);\n}\n",
        ];
        for src in timed {
            assert_eq!(hits(src).iter().filter(|h| h.1 == "sleep").count(), 1, "{src}");
        }
    }

    #[test]
    fn an_edit_to_the_loop_around_a_sleep_counts_as_a_change() {
        let src = "fn wait() {\n    let mut n = 0;\n    while n < 3 {\n        thread::sleep(D);\n        n += 1;\n    }\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        assert_eq!(found.iter().map(|h| (h.rule, h.line)).collect::<Vec<_>>(), [(Rule::Sleep, 4)]);
        assert!(touches(&found[0], Some(&[3].into_iter().collect())), "a change to the loop's condition");
        assert!(!touches(&found[0], Some(&[2].into_iter().collect())), "a change outside the loop");
    }

    #[test]
    fn an_edit_that_joins_a_spawned_sleep_counts_as_a_change() {
        let block = "#[test]\nfn t() {\n    std::thread::spawn(move || {\n        std::thread::sleep(D);\n    })\n    .join()\n    .unwrap();\n    assert_eq!(f(), 1);\n}\n";
        let bare =
            "#[test]\nfn t() {\n    std::thread::spawn(|| std::thread::sleep(D))\n        .join()\n        .unwrap();\n    assert_eq!(f(), 1);\n}\n";
        for (src, line, join) in [(block, 4, 7), (bare, 3, 5)] {
            let found = lint_file("crates/x/src/tests.rs", src, &ctx());
            assert_eq!(found.iter().map(|h| (h.rule, h.line)).collect::<Vec<_>>(), [(Rule::Sleep, line)], "{src}");
            assert!(touches(&found[0], Some(&[join].into_iter().collect())), "a change to the join: {src}");
            assert!(!touches(&found[0], Some(&[join + 1].into_iter().collect())), "a change after the statement: {src}");
        }
    }

    #[test]
    fn sleep_needs_the_thread_function() {
        let local = "fn sleep() -> u8 { 42 }\n#[test]\nfn t() {\n    assert_eq!(sleep(), 42);\n}\n";
        assert_eq!(hits(local), []);
        for import in ["use std::thread::sleep;", "use std::thread::{self, sleep};"] {
            let src = format!("{import}\n#[test]\nfn t() {{\n    sleep(D);\n    assert_eq!(f(), 42);\n}}\n");
            assert_eq!(hits(&src), [(4, "sleep")], "{import}");
        }
        for import in ["use std::thread::sleep as nap;", "use std::thread::sleep_ms;", "use std::thread::{sleep as nap};"] {
            let src = format!("{import}\nfn sleep(_: u8) {{}}\n#[test]\nfn t() {{\n    sleep(1);\n    assert_eq!(f(), 42);\n}}\n");
            assert_eq!(hits(&src), [], "{import}");
        }
        assert_eq!(hits("#[test]\nfn t() {\n    std :: thread :: sleep(D);\n    assert_eq!(f(), 1);\n}\n"), [(3, "sleep")]);
    }

    #[test]
    fn raw_include_str_paths_are_checked() {
        for literal in ["r\"../lib.rs\"", "r#\"../lib.rs\"#", "r##\"../lib.rs\"##"] {
            let src = format!("#[test]\nfn t() {{\n    let src = include_str!({literal});\n    assert_eq!(src.len(), 1);\n}}\n");
            assert_eq!(hits(&src), [(3, "reads-source")], "{literal}");
            assert_eq!(hits(&src.replace(".rs", ".svg")), [], "{literal} with a fixture");
            assert_eq!(hits_in(SOURCE_AUDITS[0], &src, &ctx()), [], "{literal} in an audit");
        }
        let walk = "#[test]\nfn t() {\n    let n = files().filter(|p| p.ends_with(r#\".rs\"#)).count();\n    assert_eq!(n, 4);\n}\n";
        assert_eq!(hits(walk), [(3, "reads-source")]);
    }

    #[test]
    fn single_letter_variables_set_in_ci_count() {
        let src = "#[test]\nfn t() {\n    let dir = std::env::var(\"X\");\n    assert_eq!(f(dir), 3);\n}\n";
        assert_eq!(hits(src), [(3, "env-gate-unset")]);
        let ctx = Ctx { ci_env: upper_words("env:\n  X: 1\n").collect(), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", src, &ctx), []);
    }

    #[test]
    fn tests_with_non_ascii_names_are_checked() {
        let src = "#[test]\nfn échec() {\n    assert!(f().is_ok());\n}\n";
        assert_eq!(lint_file("crates/x/src/tests.rs", src, &ctx()).iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(2, "échec")]);
    }

    #[test]
    fn helpers_with_non_ascii_names_count_as_checks() {
        let src = "fn vérifier(a: u8) {\n    assert_eq!(a, 1);\n}\n#[test]\nfn t() {\n    vérifier(f());\n}\n";
        let helpers = asserting_helpers(&[("crates/x/tests/it.rs".to_owned(), src.to_owned())]);
        assert!(helpers["crates/x"].contains("vérifier"), "{helpers:?}");
        let ctx = Ctx { helpers, ..Ctx::default() };
        assert_eq!(hits_in("crates/x/tests/it.rs", src, &ctx), []);
    }

    #[test]
    fn block_comment_allows_need_a_reason_before_the_closing_delimiter() {
        let bare = "#[test]\nfn t() {\n    thread::sleep(D); /* test-lint: allow sleep */\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits(bare), [(3, "sleep")]);
        assert_eq!(hits(&bare.replace("sleep */", "sleep the clock has a 2 ms step */")), []);
    }

    #[test]
    fn bindings_out_of_scope_do_not_guard_all() {
        let src = "#[test]\nfn t() {\n    let xs: Vec<u8> = vec![];\n    {\n        let xs = vec![1];\n        use_it(&xs);\n    }\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), [(8, "all-unguarded")]);
        let inside = "#[test]\nfn t() {\n    let xs: Vec<u8> = vec![];\n    {\n        let xs = vec![1];\n        assert!(xs.iter().all(|x| *x > 0));\n    }\n    use_it(&xs);\n}\n";
        assert_eq!(hits(inside), []);
    }

    #[test]
    fn counts_bound_in_a_closed_block_do_not_guard_all() {
        let src = "#[test]\nfn t() {\n    let xs = f();\n    let n = 1;\n    {\n        let n = xs.len();\n        use_it(n);\n    }\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), [(10, "all-unguarded")]);
        let same_block = src.replace("    {\n        let n = xs.len();\n        use_it(n);\n    }\n", "    let n = xs.len();\n");
        assert_eq!(hits(&same_block), []);
    }

    #[test]
    fn constants_with_several_values_are_unknown() {
        let src = "mod a { const START: usize = 0; }\nmod b {\nconst START: usize = 2;\nconst END: usize = 2;\n#[test]\nfn t() {\n    let xs: Vec<usize> = (START..END).collect();\n    assert!(xs.iter().all(|x| *x > 0));\n}\n}\n";
        assert_eq!(hits(src), [(8, "all-unguarded")]);
        assert_eq!(hits(&src.replace("mod a { const START: usize = 0; }\n", "").replace("END: usize = 2", "END: usize = 4")), []);
    }

    #[test]
    fn a_count_stops_guarding_when_its_collection_changes() {
        let src =
            "#[test]\nfn t() {\n    let mut xs = f();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        let cleared = src.replace("    assert_eq!(n, 1);", "    xs.clear();\n    assert_eq!(n, 1);");
        assert_eq!(hits(&cleared), [(7, "all-unguarded")]);
        let field = src.replace("    assert_eq!(n, 1);", "    assert_eq!(n, 1);\n    (other.xs, _) = (vec![], 0);");
        assert_eq!(hits(&field), [], "a field with the same name is another collection");
        let replaced = src.replace("    assert_eq!(n, 1);", "    assert_eq!(n, 1);\n    (xs, _) = (vec![], 0);");
        assert_eq!(hits(&replaced), [(7, "all-unguarded")]);
    }

    #[test]
    fn a_count_stops_guarding_when_its_grouped_collection_changes() {
        let src =
            "#[test]\nfn t() {\n    let mut xs = f();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        for call in ["(xs).clear();", "((xs)).clear();"] {
            let changed = src.replace("    assert!(xs", &format!("    {call}\n    assert!(xs"));
            assert_eq!(only("all-unguarded", &changed), [(7, "all-unguarded")], "{call}");
        }
    }

    #[test]
    fn checks_in_failure_messages_do_not_end_only_weak() {
        let src = "#[test]\nfn t() {\n    assert!(parse(input).is_ok(), \"{:?}\", probe().unwrap_err());\n}\n";
        assert_eq!(hits(src), [(2, "only-weak")]);
        assert_eq!(hits(&src.replace("    assert!", "    let _ = probe().unwrap_err();\n    assert!")), []);
    }

    #[test]
    fn advancing_calls_are_not_self_comparisons() {
        for operand in ["it.next()", "q.pop_front()", "rx.recv()"] {
            let src = format!("#[test]\nfn t() {{\n    assert_ne!({operand}, {operand});\n}}\n");
            assert_eq!(hits(&src), [], "{operand}");
        }
        assert_eq!(hits("#[test]\nfn t() {\n    assert_eq!(x.len(), x.len());\n}\n"), [(3, "self-compare")]);
    }

    #[test]
    fn ignore_spans_reach_a_reason_on_the_next_line() {
        let src = "#[test]\n#[ignore =\n    \"\"]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        assert_eq!(found.iter().map(|h| (h.rule, h.line, h.first, h.last)).collect::<Vec<_>>(), [(Rule::IgnoreWithoutReason, 2, 2, 3)]);
        assert!(touches(&found[0], Some(&[3].into_iter().collect())), "a change to the reason alone");
    }

    fn only(rule: &'static str, src: &str) -> Vec<(usize, &'static str)> {
        hits(src).into_iter().filter(|h| h.1 == rule).collect()
    }

    #[test]
    fn mirrors_call_the_same_function_on_both_sides() {
        let bad = "#[test]\nfn t() {\n    assert_eq!(scale(p, 2.0), scale(p, 1.0) * 2.0);\n}\n";
        assert_eq!(only("mirror", bad), [(3, "mirror")]);
        let written = "#[test]\nfn t() {\n    assert_eq!(scale(p, 2.0), Point::new(2.0, 4.0));\n}\n";
        assert_eq!(only("mirror", written), []);
        let builders = "#[test]\nfn t() {\n    assert_eq!(Some(area(a)), Some(4.0));\n    assert_eq!(a.to_string(), b.to_string());\n}\n";
        assert_eq!(only("mirror", builders), [], "a builder or conversion on both sides");
        let same = "#[test]\nfn t() {\n    assert_eq!(scale(p), scale(p));\n}\n";
        assert_eq!(only("mirror", same), [], "identical sides are self-compare's");
        let oracle = "#[test]\nfn t() {\n    assert_eq!(actual::area(s), reference::area(s) * 2.0);\n}\n";
        assert_eq!(only("mirror", oracle), [], "two functions of the same name in different paths");
        let ne = "#[test]\nfn t() {\n    assert_ne!(hash(a), hash(b));\n}\n";
        assert_eq!(only("mirror", ne), [], "two inputs that must differ");
        let allowed = "#[test]\nfn t() {\n    // test-lint: allow mirror scaling is linear by definition\n    assert_eq!(scale(p, 2.0), scale(p, 1.0) * 2.0);\n}\n";
        assert_eq!(only("mirror", allowed), [], "the allow removes the hit `bad` reports");
        let derived_arg = "#[test]\nfn t() {\n    assert_eq!(area(grow(s, 2.0)), area(s) * 4.0);\n}\n";
        assert_eq!(only("mirror", derived_arg), [(3, "mirror")], "a computed input is a quantity, not an entry");
        let swapped = "#[test]\nfn t() {\n    assert_eq!(scale(p, 1.0) * 2.0, scale(p, 2.0));\n}\n";
        assert_eq!(only("mirror", swapped), [(3, "mirror")], "the arithmetic on the left side");
    }

    #[test]
    fn mirrors_leave_out_reads_at_two_entries_and_shared_arithmetic() {
        let order = "#[test]\nfn t() {\n    assert_eq!(at(\"Graphic styles\"), at(\"Swatches\") + 1);\n    assert_eq!(at(front[0]), at(a) + 1);\n}\n";
        assert_eq!(only("mirror", order), [], "positions of two entries in one list");
        let commented = "#[test]\nfn t() {\n    assert_eq!(at(\"B\" /* later entry */), at(\"A\") + 1);\n}\n";
        assert_eq!(only("mirror", commented), [], "a comment beside a key");
        let raw = "#[test]\nfn t() {\n    assert_eq!(at(r#\"B\"#), at(r#\"A\"#) + 1);\n    assert_eq!(at(r\"B\"), at(r\"A\") + 1);\n}\n";
        assert_eq!(only("mirror", raw), [], "raw string keys");
        let spaced = "#[test]\nfn t() {\n    assert_eq!(at(\"A B\"), at(\"AB\") + 1);\n}\n";
        assert_eq!(only("mirror", spaced), [], "a space inside a key makes a different entry");
        let raw_quote = "#[test]\nfn t() {\n    assert_eq!(at(r#\"A\" B\"#), at(r#\"A\"B\"#) + 1);\n}\n";
        assert_eq!(only("mirror", raw_quote), [], "a quote inside a raw key does not end it");
        let computed = "#[test]\nfn t() {\n    assert_eq!(label(\"A\".to_owned() + \"B\"), label(\"C\") + 1);\n}\n";
        assert_eq!(only("mirror", computed), [(3, "mirror")], "a computed string is not an entry key");
        let same_key = "#[test]\nfn t() {\n    assert_eq!(at(\"A B\"), at( \"A B\" ) + 1);\n}\n";
        assert_eq!(only("mirror", same_key), [(3, "mirror")], "spaces between tokens do not");
        let offset =
            "#[test]\nfn t() {\n    assert_eq!(bounds(&s, copies[0]), bounds(&s, id) + dv);\n    assert_eq!(board(&s, 3), board(&s, 2) + step);\n}\n";
        assert_eq!(only("mirror", offset), [], "two objects of one document, one moved from the other");
        let period = "#[test]\nfn t() {\n    assert_eq!(rotate_deg(-270.0) * v, rotate_deg(90.0) * v);\n}\n";
        assert_eq!(only("mirror", period), [], "the same arithmetic on both sides");
        let tails = "#[test]\nfn t() {\n    assert_eq!(rotate_deg(-270.0) * v, rotate_deg(90.0) * w);\n}\n";
        assert_eq!(only("mirror", tails), [(3, "mirror")], "different arithmetic on each side still derives one from the other");
    }

    #[test]
    fn echoes_recognize_non_ascii_identifiers() {
        let src = "#[test]\nfn t() {\n    let 数 = compute();\n    assert_eq!(数, 42);\n}\n";
        assert_eq!(only("constant-echo", src), []);
        assert_eq!(only("fixture-only", src), []);
        let fixture = "#[test]\nfn t() {\n    let 数 = 42;\n    assert_eq!(数, 42);\n}\n";
        assert_eq!(only("fixture-only", fixture), [(2, "fixture-only")]);
    }

    #[test]
    fn echoes_check_only_constants_or_the_fixture() {
        let constant = "#[test]\nfn t() {\n    assert_eq!(MAX_ZOOM, 64.0);\n    assert!(Kind::A != Kind::B);\n}\n";
        assert_eq!(only("constant-echo", constant), [(2, "constant-echo")]);
        let fixture =
            "#[test]\nfn t() {\n    let input = vec![1, 2, 3];\n    let n = 3;\n    let _ = process(&input);\n    assert_eq!(input.len(), n);\n}\n";
        assert_eq!(only("fixture-only", fixture), [(2, "fixture-only")]);
        let result = "#[test]\nfn t() {\n    let input = vec![1, 2, 3];\n    let out = process(&input);\n    assert_eq!(out.len(), 3);\n}\n";
        assert_eq!(only("fixture-only", result), [], "the result of the code under test");
        let arm = "#[test]\nfn t() {\n    let n = 0;\n    match compute() {\n        Some(n) => assert_eq!(n, 1),\n        None => assert_eq!(n, 0),\n    }\n}\n";
        assert_eq!(only("fixture-only", arm), [], "a match arm binds its own n");
        let outer = "#[test]\nfn t() {\n    let n = 0;\n    match compute() {\n        Some(m) if m == n => assert_eq!(n, 0),\n        _ => assert_eq!(n, 0),\n    }\n}\n";
        assert_eq!(only("fixture-only", outer), [(2, "fixture-only")], "a guard reads the outer n");
        let changed = "#[test]\nfn t() {\n    let mut input = vec![1, 2, 3];\n    process(&mut input);\n    assert_eq!(input.len(), 3);\n}\n";
        assert_eq!(only("fixture-only", changed), [], "a mutable local the code changes");
        let borrowed = "#[test]\nfn t() {\n    let input = &mut [3, 1];\n    sort(input);\n    assert_eq!(*input, [1, 3]);\n}\n";
        assert_eq!(only("fixture-only", borrowed), [], "an immutable binding of a mutable reference");
        let pattern = "#[test]\nfn t() {\n    let (a, b) = split(4);\n    assert_eq!(a, 2);\n    assert_eq!(b, 2);\n}\n";
        assert_eq!(only("fixture-only", pattern), [], "a pattern binding of a result");
        let mixed = "#[test]\nfn t() {\n    assert_eq!(MAX_ZOOM, 64.0);\n    assert_eq!(zoom_in(1.0), 2.0);\n}\n";
        assert_eq!(only("constant-echo", mixed), [], "one real assertion keeps the test");
        let shadowed = "#[test]\nfn t() {\n    let x = 1;\n    let x = double(x);\n    assert_eq!(x, 2);\n}\n";
        assert_eq!(only("fixture-only", shadowed), [], "the reaching binding is a call");
        let helper = "#[test]\nfn t() {\n    assert_eq!(MAX, 4);\n    check_all();\n}\n";
        assert_eq!(only("constant-echo", helper), [], "an asserting helper");
        let printed = "#[test]\nfn t() {\n    let got = sample(1.0);\n    assert_eq!(format!(\"{got:?}\"), \"1\");\n}\n";
        assert_eq!(hits(printed), [], "format! reads a local inside its string");
        let scoped = "#[test]\nfn t() {\n    let result = compute();\n    {\n        let result = 0;\n        consume(result);\n    }\n    assert_eq!(result, 1);\n}\n";
        assert_eq!(hits(scoped), [], "a binding in a block that has ended");
        let later = "#[test]\nfn t() {\n    let x = compute();\n    let y = x;\n    let x = 0;\n    assert_eq!(y, 2);\n    assert_eq!(x, 0);\n}\n";
        assert_eq!(hits(later), [], "an initializer reads the binding that reaches it, not a later one");
        let if_let = "#[test]\nfn t() {\n    let x = 0;\n    if let Some(x) = compute() {\n        assert_eq!(x, 2);\n    }\n}\n";
        assert_eq!(only("fixture-only", if_let), [], "an `if let` binding shadows the outer one in its body");
        let struct_pattern = "#[test]\nfn t() {\n    let n = 0;\n    if let Row { n } = compute() {\n        assert_eq!(n, 2);\n    }\n}\n";
        assert_eq!(only("fixture-only", struct_pattern), [], "the braces of a struct pattern are not the body");
        let else_branch = "#[test]\nfn t() {\n    let n = 0;\n    if let Row { n } = compute() {\n        consume(n);\n    } else {\n        assert_eq!(n, 0);\n    }\n}\n";
        assert_eq!(only("fixture-only", else_branch), [(2, "fixture-only")], "the `else` branch sees the outer binding");
        let mut_pattern =
            "#[test]\nfn t() {\n    let n = 0;\n    if let Some(mut n) = compute() {\n        n += 1;\n        assert_eq!(n, 2);\n    }\n}\n";
        assert_eq!(only("fixture-only", mut_pattern), [], "`mut n` in an `if let` binds `n`");
    }

    #[test]
    fn echoes_read_through_turbofish_arguments() {
        let empty = "#[test]\nfn t() {\n    assert_eq!(Vec::<Amount>::new(), EXPECTED);\n}\n";
        assert_eq!(only("constant-echo", empty), [(2, "constant-echo")], "a builder with a turbofish");
        let later = "#[test]\nfn t() {\n    assert_eq!(vec![Box::new(1), std::vec::Vec::<u8>::new()], EXPECTED);\n}\n";
        assert_eq!(only("constant-echo", later), [(2, "constant-echo")], "a builder path after other elements");
        let ok = "#[test]\nfn t() {\n    assert_eq!(Ok::<_, String>(1), Ok(1));\n}\n";
        assert_eq!(only("constant-echo", ok), [(2, "constant-echo")], "a variant with a turbofish");
        let call = "#[test]\nfn t() {\n    assert_eq!(parse::<u8>(\"1\"), 1);\n}\n";
        assert_eq!(only("constant-echo", call), [], "a generic function called with a turbofish");
        let method = "#[test]\nfn t() {\n    let s = \"1\";\n    assert_eq!(s.parse::<u8>(), Ok(1));\n}\n";
        assert_eq!(only("fixture-only", method), [], "a method called with a turbofish");
    }

    #[test]
    fn never_run_accepts_trailing_commas_in_cfg_predicates() {
        for pred in ["not(unix,)", "not( unix , )", "all(not(unix,),)", "any(not(unix,),)"] {
            let src = format!("#[cfg({pred})]\n#[test]\nfn t() {{\n    assert_eq!(f(), 1);\n}}\n");
            assert_eq!(only("never-run", &src), [(3, "never-run")], "{pred}");
        }
        for pred in ["all(unix,)", "any(unix,)"] {
            let src = format!("#[cfg({pred})]\n#[test]\nfn t() {{\n    assert_eq!(f(), 1);\n}}\n");
            assert_eq!(only("never-run", &src), [], "{pred}");
        }
    }

    #[test]
    fn never_run_tests_are_compiled_out_on_every_ci_target() {
        let mac = "#[cfg(target_os = \"macos\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", mac), [(3, "never-run")]);
        let array_return = mac.replace("fn t() {", "fn t() -> Result<(), [u8; 2]> {");
        assert_eq!(only("never-run", &array_return), [(3, "never-run")], "a return type that holds `;`");
        let module = "#[cfg(all(test, windows))]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        assert_eq!(hits_in("crates/x/src/lib.rs", module, &ctx()).into_iter().filter(|h| h.1 == "never-run").count(), 1);
        let file = "#![cfg(target_os = \"macos\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", file), [(3, "never-run")]);
        let unix = "#[cfg(unix)]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", unix), [], "Linux runs it");
        let not_mac = "#[cfg(not(target_os = \"macos\"))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", not_mac), []);
        let raw = "#[cfg(target_os = r\"linux\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", raw), [], "a raw string value");
        let feature = "#[cfg(feature = \"gpu\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", feature), [], "a feature CI may enable");
        let any = "#[cfg(any(target_os = \"macos\", target_os = \"linux\"))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", any), []);
        let win = "#[cfg(windows)]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in("apps/vectorcraft/src/printing/tests.rs", win, &ctx()), [], "the printing workflow runs it on Windows");
        assert_eq!(hits_in("crates/x/src/tests.rs", win, &ctx()), [(3, "never-run")]);
        let other = "#[cfg(target_os = \"macos\")]\nfn helper() {}\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", other), [], "a cfg on another item");
    }

    #[test]
    fn never_run_lists_tests_that_build_on_macos_or_windows_without_failing() {
        let test = |gate: &str| format!("#[cfg({gate})]\n#[test]\nfn t() {{\n    assert_eq!(f(), 1);\n}}\n");
        let check = |path: &str, gate: &str| {
            let found = lint_file(path, &test(gate), &ctx());
            assert_eq!(found.iter().filter(|h| h.rule == Rule::NeverRun).count(), 1, "{gate} is listed");
            finish(&found, 0, 1, "base")
        };
        // A touchpad gesture test that egui can only drive on macOS.
        assert!(check("crates/ui-egui/src/tests/quickpenwheel.rs", "target_os = \"macos\"").is_ok(), "macOS");
        // A test of performance counters that only Windows has.
        assert!(check("apps/vectorcraft-cli/src/perf.rs", "windows").is_ok(), "Windows");
        assert!(check("crates/x/src/tests.rs", "all(target_os = \"macos\", target_arch = \"aarch64\")").is_ok(), "Apple silicon");
        assert!(check("crates/x/src/tests.rs", "target_os = \"ios\"").is_err(), "no desktop target builds it");
        assert!(check("crates/x/src/tests.rs", "all(windows, unix)").is_err(), "no target builds it");
        let found = lint_file("apps/vectorcraft-cli/src/perf.rs", &test("windows"), &ctx());
        assert!(found[0].note.ends_with("it builds on Windows, so run it there"), "{}", found[0].note);
    }

    #[test]
    fn module_gates_reads_each_candidate_once() {
        let paths: Vec<String> = (0..32).map(|i| format!("crates/x/src/parent/child{i}.rs")).collect();
        let parent = (0..32).map(|i| format!("mod child{i};\n")).collect::<String>();
        let files = [("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\nmod parent;\n"), ("crates/x/src/parent.rs", parent.as_str())];
        let reads = RefCell::new(HashMap::<String, usize>::new());
        let read = |p: &str| {
            *reads.borrow_mut().entry(p.to_owned()).or_default() += 1;
            files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned())
        };
        let gates = module_gates(&paths, &read, &Overrides::new());
        assert_eq!(gates.len(), paths.len(), "every child inherits the parent gate");
        let reads = reads.borrow();
        assert_eq!(reads.get("crates/x/src/lib.rs"), Some(&1), "a shared ancestor");
        assert_eq!(reads.get("crates/x/src/parent.rs"), Some(&1), "a shared parent");
        assert_eq!(reads.get("crates/x/src/parent/mod.rs"), Some(&1), "a missing candidate");
        for (path, count) in reads.iter() {
            assert_eq!(*count, 1, "candidate {path}");
        }
    }

    #[test]
    fn never_run_follows_the_cfg_of_the_mod_declaration() {
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\nmod mac;\nmod plain;\n"),
            ("crates/x/src/mac.rs", "mod inner;\n"),
            ("crates/x/src/mac/inner.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let paths: Vec<String> = ["crates/x/src/mac.rs", "crates/x/src/mac/inner.rs", "crates/x/src/plain.rs", "crates/x/tests/it.rs"]
            .into_iter()
            .map(String::from)
            .collect();
        let cfgs = module_cfgs(&paths, &read, &Overrides::new());
        assert_eq!(cfgs.get("crates/x/src/mac.rs").map(Vec::as_slice), Some(&["target_os=\"macos\"".to_owned()][..]));
        assert!(cfgs.contains_key("crates/x/src/mac/inner.rs"), "inherited through mac.rs");
        assert!(!cfgs.contains_key("crates/x/src/plain.rs") && !cfgs.contains_key("crates/x/tests/it.rs"));
        let ctx = Ctx { module_cfgs: cfgs, ..ctx() };
        let test = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        assert_eq!(hits_in("crates/x/src/mac/inner.rs", test, &ctx), [(4, "never-run")]);
        assert_eq!(hits_in("crates/x/src/plain.rs", test, &ctx), []);
    }

    #[test]
    fn never_run_follows_the_cfg_around_the_mod_declaration() {
        let child = Loaded { path: "src/child.rs", name: "child", chain: &[] };
        let declared = |src: &str, want: &Loaded| declared_cfgs(src, "src/lib.rs", want, false, Via::Any).map(|(p, _)| p);
        let inner = "#![cfg(target_os = \"macos\")]\nmod child;\n";
        assert_eq!(declared(inner, &child), Some(vec!["target_os=\"macos\"".to_owned()]));
        let block = "#[cfg(windows)]\nmod platform {\n    mod child;\n}\n";
        assert_eq!(declared(block, &child), None, "that `mod child;` loads platform/child.rs");
        let platform = ["platform".to_owned()];
        let nested = Loaded { path: "src/platform/child.rs", name: "child", chain: &platform };
        assert_eq!(declared(block, &nested), Some(vec!["windows".to_owned()]), "the gate on the inline module");
        let both = "#[cfg(windows)]\nmod platform {\n    mod child;\n}\nmod child;\n";
        assert_eq!(declared(both, &child), Some(vec![]), "the root declaration, not the one in platform");
        let gated = "#[cfg(windows)]\nconst _: () = {\n    mod child;\n};\n";
        assert_eq!(declared(gated, &child), Some(vec!["windows".to_owned()]), "a gated block that is not a module");
        assert_eq!(declared("mod child;\n", &child), Some(vec![]));
        let commented = "#[cfg(target_os = /* supported */ \"linux\")]\nmod child;\n";
        assert_eq!(declared(commented, &child), Some(vec!["target_os=\"linux\"".to_owned()]), "a comment in the predicate");
        let paths = "#[cfg(windows)]\n#[path = \"windows.rs\"]\nmod imp;\n#[cfg(not(windows))]\nmod imp;\n";
        let imp = Loaded { path: "src/imp.rs", name: "imp", chain: &[] };
        assert_eq!(declared(paths, &imp), Some(vec!["not(windows)".to_owned()]), "the declaration that loads imp.rs");
        let win = Loaded { path: "src/windows.rs", name: "windows", chain: &[] };
        assert_eq!(declared(paths, &win), Some(vec!["windows".to_owned()]), "the `#[path]` override");
        let twice = "#[cfg(target_os = \"macos\")]\nmod child;\n#[cfg(target_os = \"linux\")]\n#[path = \"child.rs\"]\nmod other;\n";
        assert_eq!(declared(twice, &child), Some(vec!["any(all(target_os=\"macos\"),all(target_os=\"linux\"))".to_owned()]));
        let attr = "#[cfg_attr(unix, cfg(target_os = \"macos\"))]\nmod child;\n";
        assert_eq!(declared(attr, &child), Some(vec!["any(not(unix),target_os=\"macos\")".to_owned()]));
    }

    #[test]
    fn never_run_reads_cfg_attr_and_commented_predicates() {
        let commented = "#[cfg(target_os = /* supported */ \"linux\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", commented), [], "Linux runs it");
        let mac = "#[cfg(target_os = \"macos\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", mac), [(3, "never-run")]);
        let nested = "#[cfg_attr(unix, cfg(target_os = \"macos\"))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", nested), [(3, "never-run")], "unix holds on every CI target, so the nested cfg applies");
        let unknown = "#[cfg_attr(feature = \"gpu\", cfg(target_os = \"macos\"))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", unknown), [], "a condition that may not hold");
    }

    #[test]
    fn a_changed_parent_declaration_counts_for_the_child_tests() {
        let files: HashMap<&str, &str> =
            [("crates/x/src/lib.rs", "mod plain;\n#[cfg(target_os = \"macos\")]\nmod child;\n"), ("crates/x/src/child.rs", "")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let gates = module_gates(&["crates/x/src/child.rs".to_owned()], &read, &Overrides::new());
        let lib = |lines: &[usize]| -> BTreeMap<String, Option<BTreeSet<usize>>> {
            [("crates/x/src/lib.rs".to_owned(), Some(lines.iter().copied().collect()))].into_iter().collect()
        };
        assert!(gate_changed(gates.get("crates/x/src/child.rs"), &lib(&[2])), "the cfg line");
        assert!(gate_changed(gates.get("crates/x/src/child.rs"), &lib(&[3])), "the declaration line");
        assert!(!gate_changed(gates.get("crates/x/src/child.rs"), &lib(&[1])), "another declaration");
        let multiline: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(all(\n    unix,\n    target_os = \"macos\",\n))]\nmod child;\nmod plain;\n"),
            ("crates/x/src/child.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| multiline.get(p).map(|s| (*s).to_owned());
        let gates = module_gates(&["crates/x/src/child.rs".to_owned()], &read, &Overrides::new());
        assert!(gate_changed(gates.get("crates/x/src/child.rs"), &lib(&[3])), "a line inside a multiline predicate");
        assert!(!gate_changed(gates.get("crates/x/src/child.rs"), &lib(&[6])), "another declaration");
        let enclosing: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(all(\n    unix,\n    target_os = \"macos\",\n))]\nmod platform {\n    mod child;\n}\nmod plain;\n"),
            ("crates/x/src/platform/child.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| enclosing.get(p).map(|s| (*s).to_owned());
        let gates = module_gates(&["crates/x/src/platform/child.rs".to_owned()], &read, &Overrides::new());
        assert!(gate_changed(gates.get("crates/x/src/platform/child.rs"), &lib(&[3])), "a line inside the inline module's predicate");
        assert!(!gate_changed(gates.get("crates/x/src/platform/child.rs"), &lib(&[8])), "a declaration outside the inline module");
    }

    #[test]
    fn never_run_follows_a_path_override_in_a_sibling_file() {
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "mod solids;\n"),
            ("crates/x/src/solids/mod.rs", "mod graphics;\n"),
            ("crates/x/src/solids/graphics.rs", "#[cfg(target_os = \"macos\")]\n#[path = \"tests_graphics.rs\"]\nmod tests;\n"),
            ("crates/x/src/solids/tests_graphics.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let child = "crates/x/src/solids/tests_graphics.rs".to_owned();
        let gates = module_gates(std::slice::from_ref(&child), &read, &overrides);
        assert_eq!(gates.get(&child).map(|g| g.preds.clone()), Some(vec!["target_os=\"macos\"".to_owned()]));
        let changed: BTreeMap<String, Option<BTreeSet<usize>>> =
            [("crates/x/src/solids/graphics.rs".to_owned(), Some([1].into_iter().collect()))].into_iter().collect();
        assert!(gate_changed(gates.get(&child), &changed), "a cfg added to the sibling's declaration");
    }

    #[test]
    fn never_run_keeps_crate_roots_independent_of_path_overrides() {
        for child in [
            "crates/x/tests/shared.rs",
            "crates/x/src/lib.rs",
            "crates/x/src/main.rs",
            "crates/x/src/bin/tool.rs",
            "crates/x/examples/demo.rs",
            "crates/x/benches/speed.rs",
            "crates/x/build.rs",
        ] {
            let declaration = format!("#[cfg(target_os = \"macos\")]\n#[path = \"{}\"]\nmod shared;\n", child.strip_prefix("crates/x/").unwrap());
            let files = [("crates/x/other.rs", declaration.as_str())];
            let read = |p: &str| files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
            let overrides = path_overrides(files);
            let ctx = Ctx { module_cfgs: module_cfgs(&[child.to_owned()], &read, &overrides), ..ctx() };
            let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
            assert_eq!(hits_in(child, test, &ctx), [], "the crate root runs independently: {child}");
            let gated = format!("#[cfg(target_os = \"macos\")]\n{test}");
            assert_eq!(hits_in(child, &gated, &ctx), [(3, "never-run")], "the root's own cfg still applies: {child}");
        }
    }

    #[test]
    fn a_report_only_base_hit_does_not_hide_a_newly_failing_gate() {
        let path = "crates/x/src/child.rs";
        let src = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n#[cfg(target_os = \"netbsd\")]\n#[test]\nfn u() {\n    assert_eq!(f(), 1);\n}\n";
        let gated = |pred: &str| Ctx { module_cfgs: [(path.to_owned(), vec![pred.to_owned()])].into_iter().collect(), ..ctx() };
        let base = lint_file(path, src, &gated("target_os=\"macos\""));
        let now = lint_file(path, src, &gated("target_os=\"netbsd\""));
        let base_off: Vec<(&str, bool)> = base.iter().filter(|h| h.rule == Rule::NeverRun).map(|h| (h.test.as_str(), h.report_only)).collect();
        assert_eq!(base_off, [("t", true), ("u", false)]);
        let off: Vec<&str> = now.iter().filter(|h| h.rule == Rule::NeverRun && !already_off(&base, src, src, h)).map(|h| h.test.as_str()).collect();
        assert_eq!(off, ["t"], "the report-only hit becomes failing; the failing hit stays off");
    }

    #[test]
    fn a_namesake_already_off_does_not_hide_a_newly_off_test() {
        let src = "#[cfg(target_os = \"macos\")]\nmod a {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\nmod b {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let path = "crates/x/src/child.rs";
        let base = lint_file(path, src, &ctx());
        let now =
            lint_file(path, src, &Ctx { module_cfgs: [(path.to_owned(), vec!["target_os=\"macos\"".to_owned()])].into_iter().collect(), ..ctx() });
        let off: Vec<usize> = now.iter().filter(|h| h.rule == Rule::NeverRun && !already_off(&base, src, src, h)).map(|h| h.line).collect();
        assert_eq!(off.len(), 1, "only the test in `b` is newly off: {off:?}");
    }

    #[test]
    fn a_test_off_at_the_base_is_matched_in_the_base_source() {
        // At the base an inline module gate turned the test off; the change removes that gate and
        // gates the parent instead, which also moves the test up a line.
        let path = "crates/x/src/child.rs";
        let before = "mod a {\n    #[test]\n    fn u() {\n        assert_eq!(f(), 1);\n    }\n}\n#[cfg(target_os = \"macos\")]\nmod b {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let after = "mod a {\n    #[test]\n    fn u() {\n        assert_eq!(f(), 1);\n    }\n}\nmod b {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let base = lint_file(path, before, &ctx());
        let now =
            lint_file(path, after, &Ctx { module_cfgs: [(path.to_owned(), vec!["target_os=\"macos\"".to_owned()])].into_iter().collect(), ..ctx() });
        let off: Vec<&str> =
            now.iter().filter(|h| h.rule == Rule::NeverRun && !already_off(&base, before, after, h)).map(|h| h.test.as_str()).collect();
        assert_eq!(off, ["u"], "`t` was already off at the base; only `u` is newly off");
    }

    #[test]
    fn a_removed_namesake_module_does_not_hide_a_newly_off_test() {
        // `a::t` was off at the base and `b::t` ran; the change deletes `mod a` and gates the parent,
        // so `b::t` is now the only `t` in the file.
        let path = "crates/x/src/child.rs";
        let before = "#[cfg(target_os = \"macos\")]\nmod a {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\nmod b {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let after = "mod b {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let base = lint_file(path, before, &ctx());
        let now =
            lint_file(path, after, &Ctx { module_cfgs: [(path.to_owned(), vec!["target_os=\"macos\"".to_owned()])].into_iter().collect(), ..ctx() });
        let off: Vec<usize> = now.iter().filter(|h| h.rule == Rule::NeverRun && !already_off(&base, before, after, h)).map(|h| h.line).collect();
        assert_eq!(off, [3], "`b::t` is newly off");
    }

    #[test]
    fn never_run_follows_a_tests_module_directory_under_src() {
        let files: HashMap<&str, &str> =
            [("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\nmod tests;\n"), ("crates/x/src/tests.rs", "mod fonts;\n")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let child = "crates/x/src/tests/fonts.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &Overrides::new()), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&child, test, &ctx), [(2, "never-run")], "src/tests holds modules, not test targets");
        assert_eq!(module_parent("crates/x/tests/fonts.rs"), None, "a test target beside src");
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\n#[path = \"../tests/common/mod.rs\"]\nmod common;\n"),
            ("crates/x/tests/smoke.rs", "mod common;\n"),
            ("crates/x/tests/common/mod.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let paths: Vec<String> = files.keys().map(|p| (*p).to_owned()).collect();
        let overrides = with_root_routes(path_overrides(files.iter().map(|(p, s)| (*p, *s))), &paths);
        let shared = "crates/x/tests/common/mod.rs".to_owned();
        let shared_ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&shared, test, &shared_ctx), [], "a test target beside it loads the shared module on every target");
        // Only a macOS-gated declaration in the target beside it loads the helper.
        let gated: HashMap<&str, &str> = [
            ("crates/x/tests/smoke.rs", "#[cfg(target_os = \"macos\")]\nmod common;\n"),
            ("crates/x/tests/other.rs", "fn main() {}\n"),
            ("crates/x/tests/common/mod.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| gated.get(p).map(|s| (*s).to_owned());
        let paths: Vec<String> = gated.keys().map(|p| (*p).to_owned()).collect();
        let overrides = with_root_routes(Overrides::new(), &paths);
        let gated_ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&shared, test, &gated_ctx), [(2, "never-run")], "the only target that loads it is macOS-only");
        let child = "crates/x/tests/common/helpers.rs".to_owned();
        let with_child: HashMap<&str, &str> =
            gated.iter().map(|(p, s)| (*p, *s)).chain([("crates/x/tests/common/mod.rs", "mod helpers;\n")]).collect();
        let read = |p: &str| with_child.get(p).map(|s| (*s).to_owned());
        let child_ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&child, test, &child_ctx), [(2, "never-run")], "a module below the helper inherits the gate");
        let ungated: HashMap<&str, &str> = gated.iter().map(|(p, s)| (*p, *s)).chain([("crates/x/tests/other.rs", "mod common;\n")]).collect();
        let read = |p: &str| ungated.get(p).map(|s| (*s).to_owned());
        let ungated_ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&shared, test, &ungated_ctx), [], "another target loads it on every target");
    }

    #[test]
    fn a_cfg_attr_path_on_an_inline_module_is_a_conditional_route() {
        let lib = "#[cfg(target_os = \"macos\")]\n#[cfg_attr(target_os = \"macos\", path = \"generated\")]\nmod platform {\n    mod child;\n}\n";
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", lib)].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        let generated = "crates/x/src/generated/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&generated), &read, &Overrides::new()), ..self::ctx() };
        assert_eq!(hits_in(&generated, test, &ctx), [(2, "never-run")], "loaded only where the macOS override applies");
        let unix = lib.replace("#[cfg(target_os = \"macos\")]\n#[cfg_attr(target_os = \"macos\"", "#[cfg_attr(unix");
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", unix.as_str())].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&generated), &read, &Overrides::new()), ..self::ctx() };
        assert_eq!(hits_in(&generated, test, &ctx), [], "the override applies on Linux and FreeBSD");
        let default = "crates/x/src/platform/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&default), &read, &Overrides::new()), ..self::ctx() };
        assert_eq!(hits_in(&default, test, &ctx), [(2, "never-run")], "the default directory is used only on Windows");
    }

    #[test]
    fn a_path_loaded_file_declares_its_modules_beside_it() {
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\n#[path = \"impl/platform.rs\"]\nmod platform;\n"),
            ("crates/x/src/impl/platform.rs", "mod child;\n"),
            ("crates/x/src/impl/child.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let child = "crates/x/src/impl/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &overrides), ..self::ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&child, test, &ctx), [(2, "never-run")], "impl/platform.rs loads impl/child.rs");
        let below = "crates/x/src/impl/platform/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&below), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&below, test, &ctx), [], "the path-loaded file does not load impl/platform/child.rs");
        let seeds = ["crates/x/src/impl/platform.rs".to_owned()];
        let all: Vec<String> = files.keys().map(|p| (*p).to_owned()).collect();
        assert!(
            descendants(&seeds, &all, &overrides, &Overrides::new(), &read, &|_| None).contains(&child),
            "a change to platform.rs reaches child.rs"
        );
    }

    #[test]
    fn a_named_route_takes_only_the_gates_of_named_declarations() {
        // `parent.rs` is loaded by name on macOS and through `#[path]` on Linux. Only the named route
        // loads `parent/child.rs`; the `#[path]` route loads `child.rs` beside `parent.rs`.
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\nmod parent;\n#[cfg(target_os = \"linux\")]\n#[path = \"parent.rs\"]\nmod p2;\n"),
            ("crates/x/src/parent.rs", "mod child;\n"),
            ("crates/x/src/parent/child.rs", ""),
            ("crates/x/src/child.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        for (child, expected) in [("crates/x/src/parent/child.rs", vec![(2, "never-run")]), ("crates/x/src/child.rs", vec![])] {
            let ctx = Ctx { module_cfgs: module_cfgs(&[child.to_owned()], &read, &overrides), ..self::ctx() };
            assert_eq!(hits_in(child, test, &ctx), expected, "{child}");
        }
    }

    #[test]
    fn a_removed_child_declaration_still_reaches_the_child() {
        let work: HashMap<&str, &str> = [
            (
                "crates/x/src/lib.rs",
                "#[path = \"impl/platform.rs\"]\nmod platform;\n#[cfg(target_os = \"macos\")]\n#[path = \"impl/child.rs\"]\nmod child;\n",
            ),
            ("crates/x/src/impl/platform.rs", ""),
            ("crates/x/src/impl/child.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| work.get(p).map(|s| (*s).to_owned());
        let read_base = |p: &str| if p == "crates/x/src/impl/platform.rs" { Some("mod child;\n".to_owned()) } else { read(p) };
        let overrides = path_overrides(work.iter().map(|(p, s)| (*p, *s)));
        let seeds = ["crates/x/src/impl/platform.rs".to_owned()];
        let all: Vec<String> = work.keys().map(|p| (*p).to_owned()).collect();
        let child = "crates/x/src/impl/child.rs".to_owned();
        assert!(!descendants(&seeds, &all, &overrides, &Overrides::new(), &read, &|_| None).contains(&child));
        assert!(
            descendants(&seeds, &all, &overrides, &Overrides::new(), &read, &read_base).contains(&child),
            "the base `mod child;` that the change removed still leads to child.rs"
        );
    }

    #[test]
    fn path_override_discovery_accepts_attribute_whitespace_in_both_trees() {
        let root = TempRepo::new("path");
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        let files = [
            ("crates/x/src/a.rs", "#[cfg(target_os = \"macos\")]\n#[ path = \"shared.rs\"]\nmod s;\n"),
            ("crates/x/src/b.rs", "#[cfg(target_os = \"macos\")]\n#[\npath = \"shared.rs\"]\nmod s;\n"),
            ("crates/x/src/decoy.rs", "// path is not a module attribute\nmod other;\n"),
        ];
        for (path, src) in files {
            std::fs::write(root.join(path), src).unwrap();
        }
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        for revision in [None, Some(base.as_str())] {
            let read = |p: &str| match revision {
                Some(base) => git(&root, &["show", &format!("{base}:{p}")]).ok(),
                None => read_small(&root, p),
            };
            let overrides = discover_path_overrides(&root, revision, &read);
            let child = "crates/x/src/shared.rs";
            let parents: BTreeSet<&str> = overrides.get(child).into_iter().flatten().map(|(p, _)| p.as_str()).collect();
            assert_eq!(parents, [files[0].0, files[1].0].into_iter().collect(), "both whitespace forms: {revision:?}");
            let ctx = Ctx { module_cfgs: module_cfgs(&[child.to_owned()], &read, &overrides), ..ctx() };
            let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
            assert_eq!(hits_in(child, test, &ctx), [(2, "never-run")], "the discovered gates apply: {revision:?}");
        }
    }

    #[test]
    fn verbatim_base_blobs_preserve_literal_line_numbers_after_blank_lines() {
        let root = TempRepo::new("verbatim");
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        let path = "crates/x/src/tests.rs";
        let src = "\n\n#[test]\nfn t() {\n    let s = \"a\n// b\n\";\n}\n";
        std::fs::write(root.join(path), src).unwrap();
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        let read = read_git_blob_verbatim(&root, &base, path, MAX_FILE).unwrap();
        assert_eq!(read, src);
        assert_eq!(lines_in_literals(&read), [6, 7].into_iter().collect());
        assert_eq!(read_git_blob_verbatim(&root, &base, path, 8), None);
        assert_eq!(read_git_blob_verbatim(&root, &base, "missing.rs", MAX_FILE), None);
    }

    #[test]
    fn base_blobs_over_the_limit_are_not_read() {
        let root = TempRepo::new("blob");
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        // 1 byte of text and 40 of trailing whitespace: the blob is 41 bytes.
        std::fs::write(root.join("crates/x/src/padded.rs"), format!("x{}", " \n".repeat(20))).unwrap();
        std::fs::write(root.join("crates/x/src/small.rs"), "fn f() {}\n").unwrap();
        std::fs::write(root.join("crates/x/src/other.txt"), "other\n").unwrap();
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        assert_eq!(read_git_blob(&root, &base, "crates/x/src/padded.rs", 8), None, "the blob's size counts, not its trimmed text");
        assert_eq!(read_git_blob(&root, &base, "crates/x/src/padded.rs", 41).as_deref(), Some("x"));
        assert_eq!(read_git_blob(&root, &base, "crates/x/src/small.rs", 10).as_deref(), Some("fn f() {}"));
        assert_eq!(read_git_blob(&root, &base, "crates/x/src/missing.rs", 10), None);
        let sizes = base_blob_sizes(&root, &base).unwrap();
        assert_eq!(sizes.get("crates/x/src/padded.rs"), Some(&41));
        assert!(!sizes.contains_key("crates/x/src/other.txt"));
        assert_eq!(read_base_blob(&root, &base, "crates/x/src/other.txt", 6, Some(&sizes)).as_deref(), Some("other"));
        assert_eq!(read_base_blob(&root, &base, "crates/x/src/other.txt", 5, Some(&sizes)), None);
        assert_eq!(read_base_blob(&root, &base, "crates/x/src/padded.rs", 8, Some(&sizes)), None);
        assert!(base_blob_sizes(&root, "missing-revision").is_none());
        // A blob over the limit is not read at all.
        let shown = RefCell::new(vec![]);
        let show = |spec: &str| {
            shown.borrow_mut().push(spec.to_owned());
            Some(String::new())
        };
        assert_eq!(read_blob("r", "big.rs", 8, |_| Some(9), show), None);
        assert_eq!(read_blob("r", "fits.rs", 8, |_| Some(8), show).as_deref(), Some(""));
        assert_eq!(read_blob(&base, "crates/x/src/padded.rs", 8, |_| sizes.get("crates/x/src/padded.rs").copied(), show), None);
        assert_eq!(read_blob(&base, "crates/x/src/padded.rs", 41, |_| sizes.get("crates/x/src/padded.rs").copied(), show).as_deref(), Some(""));
        assert_eq!(*shown.borrow(), ["r:fits.rs".to_owned(), format!("{base}:crates/x/src/padded.rs")]);
    }

    #[test]
    fn base_root_routes_come_from_the_base_tree() {
        let root = TempRepo::new("roots");
        std::fs::create_dir_all(root.join("crates/x/tests/common")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        std::fs::write(root.join("crates/x/tests/smoke.rs"), "mod common;\n").unwrap();
        std::fs::write(root.join("crates/x/tests/common/mod.rs"), "").unwrap();
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        std::fs::remove_file(root.join("crates/x/tests/smoke.rs")).unwrap();
        let shared = "crates/x/tests/common/mod.rs";
        let now = vec![shared.to_owned()];
        assert!(with_root_routes(Overrides::new(), &now).get(shared).is_none_or(|r| r.is_empty()), "no root loads it now");
        let then = base_files(&root, &base).unwrap();
        let routes = with_root_routes(Overrides::new(), &then);
        let parents: Vec<&str> = routes.get(shared).into_iter().flatten().map(|(p, _)| p.as_str()).collect();
        assert_eq!(parents, ["crates/x/tests/smoke.rs"], "the deleted root loaded it at the base");
    }

    #[test]
    fn never_run_follows_a_path_selected_by_cfg_attr() {
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg_attr(unix, path = \"live.rs\")]\nmod platform;\n#[cfg(target_os = \"macos\")]\nmod live;\n"),
            ("crates/x/src/live.rs", ""),
            ("crates/x/src/platform.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        let live = "crates/x/src/live.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&live), &read, &overrides), ..ctx() };
        assert_eq!(hits_in(&live, test, &ctx), [], "Linux loads live.rs through the cfg_attr path");
        let platform = "crates/x/src/platform.rs".to_owned();
        let gates = module_gates(std::slice::from_ref(&platform), &read, &overrides);
        assert_eq!(gates.get(&platform).map(|g| g.preds.clone()), Some(vec!["not(any(unix))".to_owned()]), "the default path elsewhere");
        let mut nested = files.clone();
        nested.insert(
            "crates/x/src/lib.rs",
            "#[cfg_attr(test, cfg_attr(unix, path = \"live.rs\"))]\nmod platform;\n#[cfg(target_os = \"macos\")]\nmod live;\n",
        );
        let read = |p: &str| nested.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(nested.iter().map(|(p, s)| (*p, *s)));
        let nested_ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&live), &read, &overrides), ..self::ctx() };
        assert_eq!(hits_in(&live, test, &nested_ctx), [], "test builds on Linux load live.rs through a nested cfg_attr path");
    }

    #[test]
    fn changed_lines_lists_both_paths_of_an_exact_rename() {
        let root = TempRepo::new("rename");
        std::fs::create_dir_all(root.join("crates/x/src/bin")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        let src = "#[path = \"../shared.rs\"]\nmod shared;\nfn main() {}\n";
        std::fs::write(root.join("crates/x/src/bin/tool.rs"), src).unwrap();
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        std::fs::create_dir_all(root.join("crates/x/src/disabled")).unwrap();
        std::fs::rename(root.join("crates/x/src/bin/tool.rs"), root.join("crates/x/src/disabled/tool.rs")).unwrap();
        git(&root, &["add", "-A"]).unwrap();
        let changed = changed_lines(&root, &base).unwrap();
        assert_eq!(changed.get("crates/x/src/bin/tool.rs"), Some(&None), "the old path counts as deleted");
        assert_eq!(changed.get("crates/x/src/disabled/tool.rs"), Some(&None), "the new path counts as added");
    }

    #[test]
    fn changed_lines_reads_a_rust_file_git_takes_for_binary() {
        let root = TempRepo::new("binary");
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        git(&root, &["init", "--quiet"]).unwrap();
        std::fs::write(root.join("crates/x/src/lib.rs"), "fn a() {}\nconst Z: &str = \"\0\";\nfn b() {}\n").unwrap();
        git(&root, &["add", "."]).unwrap();
        let base = git(&root, &["write-tree"]).unwrap();
        std::fs::write(root.join("crates/x/src/lib.rs"), "fn a() {}\nconst Z: &str = \"\0\";\nfn c() {}\n").unwrap();
        let changed = changed_lines(&root, &base).unwrap();
        assert_eq!(changed.get("crates/x/src/lib.rs"), Some(&Some([3].into_iter().collect())), "the changed third line");
    }

    #[test]
    fn never_run_joins_inline_and_override_routes() {
        for (lib, child) in [
            ("mod platform { mod child; }\nmod a;\n", "crates/x/src/platform/child.rs"),
            ("mod platform { mod nested { mod child; } }\nmod a;\n", "crates/x/src/platform/nested/child.rs"),
        ] {
            let a = format!("#[cfg(target_os = \"macos\")]\n#[path = \"{}\"]\nmod other;\n", child.strip_prefix("crates/x/src/").unwrap_or(child));
            let files = [("crates/x/src/lib.rs", lib), ("crates/x/src/a.rs", a.as_str())];
            let read = |p: &str| files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
            let overrides = path_overrides(files);
            let gates = module_gates(&[child.to_owned()], &read, &overrides);
            let ctx = Ctx { module_cfgs: gates.iter().map(|(p, g)| (p.clone(), g.preds.clone())).collect(), ..ctx() };
            let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
            assert_eq!(hits_in(child, test, &ctx), [], "the ungated inline route runs it");
            for parent in ["crates/x/src/lib.rs", "crates/x/src/a.rs"] {
                let changed = [(parent.to_owned(), Some([1].into_iter().collect()))].into_iter().collect();
                assert!(gate_changed(gates.get(child), &changed), "both routes contribute their source lines: {parent}");
            }
        }
    }

    #[test]
    fn never_run_keeps_default_and_override_files_separate() {
        let files = [
            ("crates/x/src/lib.rs", "mod a;\n"),
            ("crates/x/src/a.rs", "mod shared;\n#[cfg(target_os = \"macos\")]\n#[path = \"shared.rs\"]\nmod other;\n"),
        ];
        let read = |p: &str| files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
        let overrides = path_overrides(files);
        let paths = ["crates/x/src/shared.rs".to_owned(), "crates/x/src/a/shared.rs".to_owned()];
        let gates = module_gates(&paths, &read, &overrides);
        let ctx = Ctx { module_cfgs: gates.iter().map(|(p, g)| (p.clone(), g.preds.clone())).collect(), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&paths[0], test, &ctx), [(2, "never-run")], "only the macOS override loads this file");
        assert_eq!(hits_in(&paths[1], test, &ctx), [], "the default declaration loads the file under a/");
        let changed = [("crates/x/src/a.rs".to_owned(), Some([1].into_iter().collect()))].into_iter().collect();
        assert!(!gate_changed(gates.get(&paths[0]), &changed), "the default declaration belongs to the other file");
    }

    #[test]
    fn never_run_resolves_every_routes_ancestors() {
        for (a, b, child) in [
            ("#[path = \"shared.rs\"]\nmod s;\n", "#[path = \"shared.rs\"]\nmod s;\n", "crates/x/src/shared.rs"),
            ("mod shared;\n", "#[path = \"a/shared.rs\"]\nmod s;\n", "crates/x/src/a/shared.rs"),
        ] {
            for target in ["linux", "macos"] {
                let lib = format!("#[cfg(target_os = \"macos\")]\nmod a;\n#[cfg(target_os = \"{target}\")]\nmod b;\n");
                let files = [("crates/x/src/lib.rs", lib.as_str()), ("crates/x/src/a.rs", a), ("crates/x/src/b.rs", b)];
                let read = |p: &str| files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
                let overrides = path_overrides(files);
                let gates = module_gates(&[child.to_owned()], &read, &overrides);
                let ctx = Ctx { module_cfgs: gates.iter().map(|(p, g)| (p.clone(), g.preds.clone())).collect(), ..ctx() };
                let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
                let expected = if target == "linux" { vec![] } else { vec![(2, "never-run")] };
                assert_eq!(hits_in(child, test, &ctx), expected, "the second route's ancestors decide whether Linux runs it");
                for (parent, line) in [
                    ("crates/x/src/a.rs", if a.starts_with("#[path") { 2 } else { 1 }),
                    ("crates/x/src/b.rs", 2),
                    ("crates/x/src/lib.rs", 2),
                    ("crates/x/src/lib.rs", 4),
                ] {
                    let changed = [(parent.to_owned(), Some([line].into_iter().collect()))].into_iter().collect();
                    assert!(gate_changed(gates.get(child), &changed), "every route and its ancestors: {parent}:{line}");
                }
            }
        }
    }

    #[test]
    fn removed_module_routes_count_only_newly_off_tests() {
        let a = "crates/x/src/a.rs";
        let child = "crates/x/src/shared.rs";
        let declaration = "#[path = \"shared.rs\"]\nmod s;\n";
        let mac = "#[cfg(target_os = \"macos\")]\n#[path = \"shared.rs\"]\nmod s;\n";
        let work_files = [("crates/x/src/lib.rs", "mod a;\nmod b;\n"), (a, ""), ("crates/x/src/b.rs", mac)];
        let read_work = |p: &str| work_files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
        let overrides = path_overrides(work_files);
        let paths = [child.to_owned()];
        let gates = module_gates(&paths, &read_work, &overrides);
        let work_ctx = Ctx { module_cfgs: module_cfgs(&paths, &read_work, &overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        let hit = lint_file(child, test, &work_ctx).into_iter().find(|h| h.rule == Rule::NeverRun).unwrap();
        for (before, ran) in [(declaration, true), (mac, false)] {
            let base_files = [("crates/x/src/lib.rs", work_files[0].1), (a, before), ("crates/x/src/b.rs", mac)];
            let read_base = |p: &str| base_files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
            let base_overrides = path_overrides(base_files);
            let base_gates = module_gates(&paths, &read_base, &base_overrides);
            let base_ctx = Ctx { module_cfgs: module_cfgs(&paths, &read_base, &base_overrides), ..ctx() };
            let files = work_files.iter().map(|(p, _)| (*p).to_owned()).chain(paths.iter().cloned()).collect::<Vec<_>>();
            assert!(
                descendants(&[a.to_owned()], &files, &overrides, &base_overrides, &|_| None, &|_| None).contains(&child.to_owned()),
                "the removed route still reaches the shared tests"
            );
            for lines in [Some(BTreeSet::new()), Some([20].into_iter().collect()), None] {
                let changed = [(a.to_owned(), lines)].into_iter().collect();
                assert!(!gate_changed(gates.get(child), &changed), "the surviving route was not edited");
                let parent_changed = route_gate_changed(child, gates.get(child), base_gates.get(child), &base_overrides, &changed);
                assert!(parent_changed, "deletions and shifted lines still change a base route");
                assert_eq!(parent_changed && !already_off(&lint_file(child, test, &base_ctx), test, test, &hit), ran);
                assert!(
                    route_gate_changed(child, gates.get(child), None, &base_overrides, &changed),
                    "a base route parent counts even without inherited predicates"
                );
            }
            let changed = [("crates/x/src/lib.rs".to_owned(), Some([20].into_iter().collect()))].into_iter().collect();
            assert!(
                route_gate_changed(child, gates.get(child), base_gates.get(child), &base_overrides, &changed),
                "an edited base ancestor counts even when its old line numbers do not match"
            );
        }
    }

    #[test]
    fn base_path_overrides_follow_declarations_before_a_move() {
        let a = "crates/x/src/a.rs";
        let b = "crates/x/src/b.rs";
        let child = "crates/x/src/shared.rs";
        let lib = "#[cfg(target_os = \"macos\")]\nmod a;\n#[cfg(target_os = \"macos\")]\nmod b;\n";
        let declaration = "#[path = \"shared.rs\"]\nmod s;\n";
        let base_files = [("crates/x/src/lib.rs", lib), (a, declaration), (b, "")];
        let work_files = [("crates/x/src/lib.rs", lib), (a, ""), (b, declaration)];
        let read_base = |p: &str| base_files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
        let read_work = |p: &str| work_files.iter().find(|(path, _)| *path == p).map(|(_, s)| (*s).to_owned());
        let base_overrides = listed_path_overrides(&format!("before:{a}\0"), Some("before"), &read_base);
        let work_overrides = listed_path_overrides(&format!("{b}\0"), None, &read_work);
        let paths = [child.to_owned()];
        let base_ctx = Ctx { module_cfgs: module_cfgs(&paths, &read_base, &base_overrides), ..ctx() };
        let work_ctx = Ctx { module_cfgs: module_cfgs(&paths, &read_work, &work_overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(child, test, &work_ctx), [(2, "never-run")]);
        assert_eq!(hits_in(child, test, &base_ctx), [(2, "never-run")], "the test was already off before the equally gated declaration moved");
    }

    #[test]
    fn never_run_joins_two_inline_routes_from_one_file() {
        let a = "#[cfg(target_os = \"macos\")]\nmod m {\n    #[path = \"../shared.rs\"]\n    mod s;\n}\nmod n {\n    #[path = \"../shared.rs\"]\n    mod s;\n}\n";
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", "mod a;\n"), ("crates/x/src/a.rs", a)].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let shared = "crates/x/src/a/shared.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&shared, test, &ctx), [], "the ungated route through `n` runs it");
    }

    #[test]
    fn a_detached_module_is_not_an_ungated_route() {
        let decl = "#[path = \"shared.rs\"]\nmod s;\n";
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        let shared = "crates/x/src/shared.rs".to_owned();
        for (lib, off) in [("#[cfg(target_os = \"macos\")]\nmod b;\n", true), ("mod a;\n#[cfg(target_os = \"macos\")]\nmod b;\n", false)] {
            let files: HashMap<&str, &str> =
                [("crates/x/src/lib.rs", lib), ("crates/x/src/a.rs", decl), ("crates/x/src/b.rs", decl)].into_iter().collect();
            let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
            let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
            let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..ctx() };
            let want: &[(usize, &str)] = if off { &[(2, "never-run")] } else { &[] };
            assert_eq!(hits_in(&shared, test, &ctx), want, "{lib}");
        }
    }

    #[test]
    fn a_path_on_an_inline_module_sets_its_directory() {
        let lib = "#[cfg(target_os = \"macos\")]\n#[path = \"platform_impl\"]\nmod platform {\n    mod child;\n}\n";
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", lib)].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let child = "crates/x/src/platform_impl/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &Overrides::new()), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&child, test, &ctx), [(2, "never-run")]);
    }

    #[test]
    fn cfg_values_compare_decoded_strings() {
        let linux = &CI_TARGETS[0];
        assert_eq!(cfg_value("target_os=\"\\x6cinux\"", linux), Some(true));
        assert_eq!(cfg_value("target_os=\"\\u{6c}inux\"", linux), Some(true));
        assert_eq!(cfg_value("target_os=r\"linux\"", linux), Some(true));
        assert_eq!(cfg_value("target_os=r\"\\x6cinux\"", linux), Some(false), "a raw string is not decoded");
        assert_eq!(cfg_value("target_family=r#\"unix\"#", linux), Some(true));
        assert_eq!(cfg_value("target_family=r#\"\"unix\"\"#", linux), Some(false), "quotes inside a raw string are part of the value");
    }

    #[test]
    fn path_override_listings_are_nul_separated() {
        let files: HashMap<&str, &str> =
            [("crates/x/src/a.rs", "#[path = \"s.rs\"]\nmod s;\n"), ("crates/x/src/caf\u{e9}.rs", "#[path = \"t.rs\"]\nmod t;\n")]
                .into_iter()
                .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let got = listed_path_overrides("base:crates/x/src/a.rs\0base:crates/x/src/caf\u{e9}.rs\0", Some("base"), &read);
        assert!(got.contains_key("crates/x/src/s.rs"), "{got:?}");
        assert!(got.contains_key("crates/x/src/t.rs"), "{got:?}");
    }

    #[test]
    fn deleted_files_are_kept_as_changed() {
        let diff = "diff --git a/crates/x/src/bin/tool.rs b/crates/x/src/bin/tool.rs\ndeleted file mode 100644\n--- a/crates/x/src/bin/tool.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-#[path = \"../shared.rs\"]\n-mod shared;\n";
        let got = parse_diff(diff, &|_, _| false);
        assert_eq!(got.get("crates/x/src/bin/tool.rs"), Some(&None), "{got:?}");
        let base: Overrides = [("crates/x/src/shared.rs".to_owned(), vec![("crates/x/src/bin/tool.rs".to_owned(), vec![])])].into_iter().collect();
        let seeds: Vec<String> = got.keys().cloned().collect();
        let files = ["crates/x/src/shared.rs".to_owned()];
        assert_eq!(descendants(&seeds, &files, &Overrides::new(), &base, &|_| None, &|_| None), ["crates/x/src/shared.rs"]);
    }

    #[test]
    fn a_changed_file_reaches_the_files_its_path_loaded_modules_load() {
        let files: Vec<String> = ["src/solids/graphics.rs", "src/solids/map_art.rs", "src/solids/tests_map_art.rs", "src/solids/other.rs"]
            .into_iter()
            .map(String::from)
            .collect();
        let sources = [
            ("src/solids/graphics.rs", "#[path = \"map_art.rs\"]\nmod art;\n"),
            ("src/solids/map_art.rs", "#[path = \"tests_map_art.rs\"]\nmod tests;\n"),
        ];
        let overrides = path_overrides(sources);
        let read = |p: &str| sources.iter().find(|(f, _)| *f == p).map(|(_, s)| (*s).to_owned());
        let found = descendants(&["src/solids/graphics.rs".to_owned()], &files, &overrides, &Overrides::new(), &read, &|_| None);
        assert_eq!(found, ["src/solids/map_art.rs", "src/solids/tests_map_art.rs"], "through map_art.rs, and not other.rs");
    }

    #[test]
    fn never_run_counts_every_line_of_a_multiline_test_gate() {
        let src =
            "#[cfg(all(\n    unix,\n    target_os = \"macos\",\n))]\nmod mac {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::NeverRun).unwrap();
        assert!(touches(hit, Some(&[3].into_iter().collect())), "an edit inside the predicate");
    }

    #[test]
    fn never_run_skips_later_attributes_and_true_gates() {
        let case = "#[cfg(windows)]\n#[test_case(1; \"one\")]\nfn t(n: usize) {\n    assert_eq!(f(n), 2);\n}\n";
        assert_eq!(only("never-run", case), [(3, "never-run")], "a `;` inside a later attribute");
        let commented = "#[cfg(target_os = /* supported */ \"linux\")]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", commented), [], "a comment inside the predicate");
        let unix = "#[cfg(unix)]\nmod u {\n    #[cfg(target_os = \"macos\")]\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let found = lint_file("crates/x/src/tests.rs", unix, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::NeverRun).unwrap();
        assert!(!touches(hit, Some(&[1].into_iter().collect())), "cfg(unix) holds on Linux and FreeBSD");
        assert!(touches(hit, Some(&[3].into_iter().collect())), "the macOS-only cfg on the test");
    }

    #[test]
    fn never_run_takes_every_declaration_of_a_module() {
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", "#[cfg(windows)]\nmod child;\n#[cfg(unix)]\nmod child;\n")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let both = Ctx { module_cfgs: module_cfgs(&["crates/x/src/child.rs".to_owned()], &read, &Overrides::new()), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in("crates/x/src/child.rs", test, &both), [], "the unix declaration builds it on Linux");
        let files: HashMap<&str, &str> = [("crates/x/src/lib.rs", "#[cfg(windows)]\nmod child;\n")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let windows = Ctx { module_cfgs: module_cfgs(&["crates/x/src/child.rs".to_owned()], &read, &Overrides::new()), ..ctx() };
        assert_eq!(hits_in("crates/x/src/child.rs", test, &windows), [(2, "never-run")]);
    }

    #[test]
    fn never_run_hits_cover_the_attribute_that_turns_the_test_off() {
        let src = "#[cfg(target_os = \"macos\")]\nmod mac {\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::NeverRun).map(|h| (h.first, h.line, h.gates.clone()));
        assert_eq!(hit, Some((3, 4, vec![1])));
        assert!(touches(found.iter().find(|h| h.rule == Rule::NeverRun).unwrap(), Some(&[1].into_iter().collect())), "a change to the cfg alone");
        let helper =
            "#[cfg(target_os = \"macos\")]\nmod mac {\n    fn helper() {}\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let found = lint_file("crates/x/src/tests.rs", helper, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::NeverRun).unwrap();
        assert!(!touches(hit, Some(&[3].into_iter().collect())), "a helper between the module cfg and the test");
        let two = "#[cfg(target_os = \"macos\")]\nmod mac {\n    // test-lint: allow never-run checks the macOS menu bar\n    #[test]\n    fn t() {\n        assert_eq!(f(), 1);\n    }\n    #[test]\n    fn u() {\n        assert_eq!(f(), 1);\n    }\n}\n";
        let left: Vec<usize> = lint_file("crates/x/src/tests.rs", two, &ctx()).iter().filter(|h| h.rule == Rule::NeverRun).map(|h| h.line).collect();
        assert_eq!(left, [9], "an allow above one test leaves the next one reported");
    }

    #[test]
    fn exact_pixels_compare_a_rect_with_numbers() {
        let ui = |body: &str| format!("use egui::Rect;\n#[test]\nfn t() {{\n    {body}\n}}\n");
        let px = |body: &str| only("exact-pixel", &ui(body));
        assert_eq!(px("assert_eq!(button_rect.min.x, 12.0);"), [(4, "exact-pixel")]);
        assert_eq!(px("assert_eq!(resp.rect, Rect::from_min_size(pos2(0.0, 20.0), vec2(80.0, 24.0)));"), [(4, "exact-pixel")]);
        assert_eq!(px("assert!(rect.width() == 120.0);"), [(4, "exact-pixel")]);
        assert_eq!(px("assert!(panel_rect.contains_rect(button_rect));"), [], "a relationship");
        assert_eq!(px("assert!(rect.width() >= SPACING);"), []);
        assert_eq!(px("assert_eq!(left_rect.width() - right_rect.width(), 0.0);"), [], "two rects compared by their difference");
        assert_eq!(px("assert_eq!(left_rect.width(), 120.0);"), [(4, "exact-pixel")]);
        assert_eq!(px("assert_eq!(rects.len(), 3);"), [], "a count");
        assert_eq!(px("assert_eq!(correct, 3);"), [], "a word that only contains rect");
        assert_eq!(px("assert_eq!(tabs_rect(&app).min.y, 0.0);"), [(4, "exact-pixel")], "a call that returns a rect");
        assert_eq!(px("assert_eq!(doc.artboards[1].rect.width(), 100.0);"), [], "document geometry in a UI test");
        assert_eq!(px("assert_eq!(dock_rect.width(), 120.0);"), [(4, "exact-pixel")], "a name that only starts with doc");
        assert_eq!(px("assert_eq!((rect.x0, rect.y0), (200.0, 200.0));"), [], "document corners");
        assert_eq!(px("assert_eq!(rgb8(&fill_color(&app, rect)), [255, 255, 255]);"), [], "a rect passed on");
        assert_eq!(px("assert_eq!(count_items(button_rect), 3);"), [], "a rect passed to a call");
        assert_eq!(px("assert_eq!(column_for_x(button_rect.min.x), 2);"), [], "a coordinate passed to a call");
        assert_eq!(px("assert_eq!((button_rect.width()), 120.0);"), [(4, "exact-pixel")], "grouping parentheses");
        assert_eq!(px("assert_eq!(button_rect.width() / panel_rect.width(), 0.5);"), [], "a ratio");
        let engine = "#[test]\nfn t() {\n    assert_eq!(art_rect.width(), 10.0);\n}\n";
        assert_eq!(only("exact-pixel", engine), [], "document geometry outside UI code");
    }

    #[test]
    fn exact_pixels_count_changes_through_the_second_operand() {
        let src = "use egui::Rect;\n#[test]\nfn t() {\n    assert_eq!(\n        button_rect.width(),\n        120.0,\n        \"width\"\n    );\n}\n";
        let found: Vec<Hit> = lint_file("crates/x/src/tests.rs", src, &ctx()).into_iter().filter(|h| h.rule == Rule::ExactPixel).collect();
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        assert_eq!((hit.line, hit.first, hit.last), (4, 4, 6));
        for line in [4, 5, 6] {
            assert!(touches(hit, Some(&[line].into_iter().collect())), "changed line {line}");
        }
        for line in [3, 7, 8] {
            assert!(!touches(hit, Some(&[line].into_iter().collect())), "changed line {line}");
        }
        let plain =
            "use egui::Rect;\n#[test]\nfn t() {\n    assert!(\n        button_rect.width()\n            == 120.0,\n        \"width\"\n    );\n}\n";
        let found: Vec<Hit> = lint_file("crates/x/src/tests.rs", plain, &ctx()).into_iter().filter(|h| h.rule == Rule::ExactPixel).collect();
        assert_eq!(found.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(4, 6)], "a plain assertion's condition");
    }

    #[test]
    fn mirrors_count_changes_through_the_second_operand() {
        let src = "#[test]\nfn t() {\n    assert_eq!(\n        scale(p, 2.0),\n        scale(p, 1.0) * 2.0,\n        \"comparison\"\n    );\n}\n";
        let found: Vec<Hit> = lint_file("crates/x/src/tests.rs", src, &ctx()).into_iter().filter(|h| h.rule == Rule::Mirror).collect();
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        assert_eq!((hit.first, hit.last), (3, 5));
        assert!(touches(hit, Some(&[5].into_iter().collect())), "a change to the second operand");
        assert!(!touches(hit, Some(&[6].into_iter().collect())), "a change to the message");
    }

    #[test]
    fn reads_source_covers_read_to_string_of_rust_files() {
        let read = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"src/lib.rs\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", read), [(3, "reads-source")]);
        let data = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"data.json\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", data), []);
        let comment = "#[test]\nfn t() {\n    let s = fs::read_to_string(/* formerly \"input.rs\" */ \"data.json\").unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", comment), [], "a Rust path only in a comment");
        let dir = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"fixtures.rs\").join(\"data.json\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", dir), [], "a directory named like a Rust file");
        let unknown = "#[test]\nfn t() {\n    let name = \"data.json\";\n    let s = fs::read_to_string(root.join(\"fixtures.rs\").join(name)).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", unknown), [], "a final component that is not a literal");
        let joined =
            "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"src\").join(\"lib.rs\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", joined), [(3, "reads-source")], "a final join that names a .rs file");
        let nested = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(if root.join(\"config.rs\").exists() { \"a.json\" } else { \"b.json\" })).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", nested), [], "a join inside the outer join's argument");
        let extension = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"sample.rs\").with_extension(\"json\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", extension), [], "a final extension that is not rs");
        let to_rs = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"lib.txt\").with_extension(\"rs\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", to_rs), [(3, "reads-source")], "a final extension of rs");
        let ext_var = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"sample.rs\").with_extension(ext)).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", ext_var), [], "a final extension that is not a literal");
        let formatted = "#[test]\nfn t() {\n    let s = fs::read_to_string(format!(\"fixtures/{}.txt\", \"lib.rs\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", formatted), [], "a format argument is not the file read");
        let format_rs =
            "#[test]\nfn t() {\n    let s = fs::read_to_string(format!(\"{}/lib.rs\", dir)).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", format_rs), [(3, "reads-source")], "a format string that names a .rs file");
        let grouped_ext = "#[test]\nfn t() {\n    let s = fs::read_to_string((root.join(\"sample.rs\").with_extension(ext))).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", grouped_ext), [], "grouping around the argument hides no step");
        let grouped_rs =
            "#[test]\nfn t() {\n    let s = fs::read_to_string(&(root.join(\"src/lib.rs\"))).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", grouped_rs), [(3, "reads-source")], "a grouped join that names a .rs file");
        let computed = "#[test]\nfn t() {\n    let s = fs::read_to_string(root.join(\"data.json\".trim_end_matches(\".rs\"))).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", computed), [], "a computed file name is not its last literal");
        let wrapped = "#[test]\nfn t() {\n    let s = fs::read_to_string(Path::new(\"src/lib.rs\")).unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", wrapped), [(3, "reads-source")], "a literal inside Path::new");
        let split = "#[test]\nfn t() {\n    let s = fs::read_to_string(\n        \"src/lib.rs\",\n    )\n    .unwrap();\n    assert!(s.contains(\"x\"));\n}\n";
        let found = lint_file("crates/x/src/tests.rs", split, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::ReadsSource).unwrap();
        assert_eq!((hit.line, hit.last), (3, 5), "the span runs through the path on the next line");
        assert!(touches(hit, Some(&[4].into_iter().collect())));
    }

    #[test]
    fn weak_predicates_keep_the_polarity_of_a_negation() {
        assert!(weak_predicate("parse(input).is_ok()"));
        assert!(weak_predicate("!xs.is_empty()"));
        assert!(!weak_predicate("!parse(input).is_ok()"), "a rejection");
        assert!(!weak_predicate("!x.is_some()"), "an absence");
        assert!(weak_predicate("!!x.is_some()"));
    }

    #[test]
    fn negated_membership_checks_are_not_presence_checks() {
        assert!(!weak_predicate("!errors_for(c).contains(&Error::Unexpected)"));
        assert!(!weak_predicate("!map.contains_key(&k)"));
        assert!(weak_predicate("!items.is_empty()"));
        assert!(weak_predicate("errors_for(c).contains(&Error::Expected)"));
    }

    #[test]
    fn a_for_binding_shadows_the_outer_one_in_its_body() {
        let looped = "#[test]\nfn t() {\n    let n = 0;\n    for n in results() {\n        assert_eq!(n, 1);\n    }\n}\n";
        assert_eq!(only("fixture-only", looped), []);
        let broken = "#[test]\nfn t() {\n    let n = 0;\n    for n in\n        results()\n    {\n        assert_eq!(n, 1);\n    }\n}\n";
        assert_eq!(only("fixture-only", broken), [], "a line break after `in`");
        let braced = "#[test]\nfn t() {\n    let n = 0;\n    for n in { [compute()] } {\n        assert_eq!(n, 1);\n    }\n}\n";
        assert_eq!(only("fixture-only", braced), [], "a block expression as the iterator");
        let after = "#[test]\nfn t() {\n    let n = 0;\n    for n in results() {\n        consume(n);\n    }\n    assert_eq!(n, 0);\n}\n";
        assert_eq!(only("fixture-only", after), [(2, "fixture-only")], "the outer binding after the loop");
        let mutable = "#[test]\nfn t() {\n    let n = 0;\n    for mut n in results() {\n        n += 1;\n        assert_eq!(n, 2);\n    }\n}\n";
        assert_eq!(only("fixture-only", mutable), [], "`mut n` binds `n`");
        let destructured = "#[test]\nfn t() {\n    let n = 0;\n    for Row { n } in rows() {\n        assert_eq!(n, 2);\n    }\n}\n";
        assert_eq!(only("fixture-only", destructured), [], "the braces of a struct pattern are not the loop body");
        let mut_after = "#[test]\nfn t() {\n    let n = 0;\n    for mut n in results() {\n        consume(n);\n    }\n    assert_eq!(n, 0);\n}\n";
        assert_eq!(only("fixture-only", mut_after), [(2, "fixture-only")], "the outer binding after a `mut` loop");
    }

    #[test]
    fn a_closure_parameter_shadows_the_outer_binding_in_its_body() {
        let closure = "#[test]\nfn t() {\n    let n = 0;\n    results().into_iter().for_each(|n| assert_eq!(n, 1));\n}\n";
        assert_eq!(only("fixture-only", closure), []);
        let block = "#[test]\nfn t() {\n    let n = 0;\n    results().into_iter().for_each(move |n| {\n        assert_eq!(n, 1);\n    });\n}\n";
        assert_eq!(only("fixture-only", block), [], "a block body");
        let captured = "#[test]\nfn t() {\n    let n = 0;\n    results().into_iter().for_each(|m| assert_eq!(n, 0));\n}\n";
        assert_eq!(only("fixture-only", captured), [(2, "fixture-only")], "an unshadowed name is the captured fixture");
    }

    #[test]
    fn nested_cfg_attr_gates_apply() {
        let nested = "#[cfg_attr(unix, cfg_attr(test, cfg(target_os = \"macos\")))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", nested), [(3, "never-run")]);
        let unknown = "#[cfg_attr(unix, cfg_attr(feature = \"gpu\", cfg(target_os = \"macos\")))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", unknown), []);
        let bracket = "#[cfg(any(target_os = \"(\", unix))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", bracket), [], "a bracket inside a string value");
        let comma = "#[cfg_attr(target_os = \",\", cfg(windows))]\n#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(only("never-run", comma), [], "a comma inside the condition's value");
        let src = "#[cfg_attr(unix, path = \"a,b.rs\")]\nmod x;\n";
        assert_eq!(cfg_attr_paths(&mask(src), src.as_bytes(), 0, src.len()), [("unix".to_owned(), "a,b.rs".to_owned())]);
        let raw = "#[cfg_attr(unix, path = r#\"a.rs\"#)]\nmod x;\n";
        assert_eq!(cfg_attr_paths(&mask(raw), raw.as_bytes(), 0, raw.len()), [("unix".to_owned(), "a.rs".to_owned())]);
        let escaped = "#[cfg_attr(unix, path = \"\\x61.rs\")]\nmod x;\n";
        assert_eq!(cfg_attr_paths(&mask(escaped), escaped.as_bytes(), 0, escaped.len()), [("unix".to_owned(), "a.rs".to_owned())]);
        let raw_escape = "#[cfg_attr(unix, path = r\"\\x61.rs\")]\nmod x;\n";
        assert_eq!(cfg_attr_paths(&mask(raw_escape), raw_escape.as_bytes(), 0, raw_escape.len()), [("unix".to_owned(), "\\x61.rs".to_owned())]);
        let nested_path = "#[cfg_attr(test, cfg_attr(unix, path = \"a.rs\"))]\nmod x;\n";
        assert_eq!(
            cfg_attr_paths(&mask(nested_path), nested_path.as_bytes(), 0, nested_path.len()),
            [("all(test,unix)".to_owned(), "a.rs".to_owned())],
            "a path inside a nested cfg_attr"
        );
    }

    #[test]
    fn conditional_paths_decode_string_continuations() {
        for newline in ["\n", "\r\n"] {
            let src = format!("#[cfg_attr(unix, path = \"chi\\{newline} \t\r\n    ld.rs\")]\nmod c;\n");
            assert_eq!(cfg_attr_paths(&mask(&src), src.as_bytes(), 0, src.len()), [("unix".to_owned(), "child.rs".to_owned())]);
        }
        let src = "#[cfg_attr(unix, path = \"child file.rs\")]\nmod c;\n";
        assert_eq!(cfg_attr_paths(&mask(src), src.as_bytes(), 0, src.len()), [("unix".to_owned(), "child file.rs".to_owned())]);
        let raw = "#[cfg_attr(unix, path = r\"chi\\\n    ld.rs\")]\nmod c;\n";
        assert_eq!(cfg_attr_paths(&mask(raw), raw.as_bytes(), 0, raw.len()), [("unix".to_owned(), "chi\\\n    ld.rs".to_owned())]);
    }

    #[test]
    fn conditional_paths_keep_sibling_cfg_gates_with_brackets_in_filenames() {
        let files: HashMap<&str, &str> =
            [("crates/x/src/lib.rs", "#[cfg_attr(unix, path = \"mac[.rs\", cfg(target_os = \"macos\"))]\nmod platform;\n")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let child = "crates/x/src/mac[.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&child, test, &ctx), [(2, "never-run")]);
    }

    #[test]
    fn path_attributes_accept_raw_strings() {
        for src in ["#[path = r\"shared.rs\"]\nmod s;\n", "#[path = r#\"shared.rs\"#]\nmod s;\n", "#[path = \"shared.rs\"]\nmod s;\n"] {
            assert_eq!(path_attr(&mask(src), src.as_bytes(), 0, src.len()).as_deref(), Some("shared.rs"), "{src}");
        }
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "mod a;\nmod b;\n"),
            ("crates/x/src/a.rs", "#[path = r\"shared.rs\"]\nmod s;\n"),
            ("crates/x/src/b.rs", "#[cfg(target_os = \"macos\")]\n#[path = \"shared.rs\"]\nmod s;\n"),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let shared = "crates/x/src/shared.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&shared), &read, &overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&shared, test, &ctx), [], "the raw-string route runs it on Linux");
    }

    #[test]
    fn path_attributes_decode_escapes_in_ordinary_strings() {
        let escaped = "#[path = \"\\x63hild.rs\"]\nmod c;\n";
        assert_eq!(path_attr(&mask(escaped), escaped.as_bytes(), 0, escaped.len()).as_deref(), Some("child.rs"));
        let raw = "#[path = r\"\\x63hild.rs\"]\nmod c;\n";
        assert_eq!(path_attr(&mask(raw), raw.as_bytes(), 0, raw.len()).as_deref(), Some("\\x63hild.rs"), "a raw string keeps its backslash");
    }

    #[test]
    fn an_escaped_plain_path_after_a_cfg_attr_path_is_the_fallback_route() {
        // Linux loads `child.rs` through the plain attribute, the fallback of the `cfg_attr` override.
        let files: HashMap<&str, &str> =
            [("crates/x/src/lib.rs", "#[cfg_attr(windows, path = \"child.rs\")]\n#[path = \"\\x63hild.rs\"]\nmod c;\n")].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let overrides = path_overrides(files.iter().map(|(p, s)| (*p, *s)));
        let child = "crates/x/src/child.rs".to_owned();
        let ctx = Ctx { module_cfgs: module_cfgs(std::slice::from_ref(&child), &read, &overrides), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in(&child, test, &ctx), [], "the plain attribute's route runs it on Linux");
    }

    #[test]
    fn a_module_loaded_by_two_roots_runs_if_either_runs_it() {
        let files: HashMap<&str, &str> = [
            ("crates/x/src/lib.rs", "#[cfg(target_os = \"macos\")]\nmod shared;\n"),
            ("crates/x/src/main.rs", "mod shared;\n"),
            ("crates/x/src/shared.rs", ""),
        ]
        .into_iter()
        .collect();
        let read = |p: &str| files.get(p).map(|s| (*s).to_owned());
        let ctx = Ctx { module_cfgs: module_cfgs(&["crates/x/src/shared.rs".to_owned()], &read, &Overrides::new()), ..ctx() };
        let test = "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n";
        assert_eq!(hits_in("crates/x/src/shared.rs", test, &ctx), []);
    }

    #[test]
    fn a_files_own_helper_decides_over_one_of_the_same_name_in_another_file() {
        let own = "fn near(a: f64) { assert!(a < 1.0); }\n#[test]\nfn t() {\n    near(f());\n}\n";
        let other = "fn near(a: f64) -> bool { a < 1.0 }\n#[test]\nfn u() {\n    assert!(near(f()));\n}\n";
        let caller = "#[test]\nfn v() {\n    near(f());\n}\n";
        let files = [
            ("crates/x/tests/it/own.rs".to_owned(), own.to_owned()),
            ("crates/x/tests/it/other.rs".to_owned(), other.to_owned()),
            ("crates/x/tests/it/caller.rs".to_owned(), caller.to_owned()),
        ];
        let ctx = Ctx { helpers: asserting_helpers(&files), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/tests/it/own.rs", own, &ctx), [], "the file's own near asserts");
        let qualified = own.replace("    near(f());", "    other::near(f());");
        let files = [files[0].clone(), files[1].clone(), ("crates/x/tests/it/q.rs".to_owned(), qualified.clone())];
        let ctx_q = Ctx { helpers: asserting_helpers(&files), ..Ctx::default() };
        assert_eq!(
            hits_in("crates/x/tests/it/q.rs", &qualified, &ctx_q),
            [(3, "no-assertion")],
            "a call with a path may reach the other file's near"
        );
        assert_eq!(
            hits_in("crates/x/tests/it/caller.rs", caller, &ctx),
            [(2, "no-assertion")],
            "a file that defines none cannot tell which it reaches"
        );
        let nested = "mod a {\n    fn near(a: f64) { assert!(a < 1.0); }\n}\nuse other::*;\n#[test]\nfn t() {\n    near(f());\n}\n";
        let files = [("crates/x/tests/it/nested.rs".to_owned(), nested.to_owned()), files[1].clone()];
        let ctx_nested = Ctx { helpers: asserting_helpers(&files), ..Ctx::default() };
        assert_eq!(
            hits_in("crates/x/tests/it/nested.rs", nested, &ctx_nested),
            [(6, "no-assertion")],
            "a helper inside an inline module does not decide for the file's top-level call"
        );
        let inner =
            "fn near(a: f64) { assert!(a < 1.0); }\nmod inner {\n    use super::other::*;\n    #[test]\n    fn t() {\n        near(f());\n    }\n}\n";
        let files = [("crates/x/tests/it/inner.rs".to_owned(), inner.to_owned()), files[1].clone()];
        let ctx_inner = Ctx { helpers: asserting_helpers(&files), ..Ctx::default() };
        assert_eq!(
            hits_in("crates/x/tests/it/inner.rs", inner, &ctx_inner),
            [(5, "no-assertion")],
            "a test inside an inline module may import the other file's near"
        );
        let local = "#[test]\nfn t() {\n    fn near(a: f64) { assert!(a < 1.0); }\n    assert!(f());\n}\n#[test]\nfn u() {\n    near(f());\n}\n";
        let files = [("crates/x/tests/it/local.rs".to_owned(), local.to_owned()), files[1].clone()];
        let ctx_local = Ctx { helpers: asserting_helpers(&files), ..Ctx::default() };
        assert_eq!(
            hits_in("crates/x/tests/it/local.rs", local, &ctx_local),
            [(7, "no-assertion")],
            "a helper inside a test does not decide for another test's call"
        );
    }

    #[test]
    fn census_follows_the_calls_that_run_for_each_entry() {
        let census_in = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| census_in(&loop_of(body));
        assert_eq!(census("assert!(menu(c).is_some() || verify_fallback(c).is_ok());"), [(2, "census")], "a helper after || can be skipped");
        assert_eq!(census("assert!(menu(c).is_some() && verify_fallback(c).is_ok());"), [], "a helper after && runs");
        assert_eq!(census("assert!(menu(c).is_some()); { let c = fallback(); app.run(c); }"), [(2, "census")], "a shadowed entry name");
        assert_eq!(census("assert!(menu(c).is_some()); app.run(c);"), [], "the entry itself");
        assert_eq!(census("let _run = || app.run(c); assert!(menu(c).is_some());"), [(2, "census")], "a closure that is never called");
        assert_eq!(
            census("let _run = || { let r = app.run(c); r }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block closure that is never called"
        );
        assert_eq!(census("let run = || { let r = app.run(c); r }; assert!(run().is_ok());"), [], "a block closure the loop calls");
        assert_eq!(
            census("let params = fallback(); app.run(params); let params = c; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a binding from the entry does not reach back to an earlier use of its name"
        );
        assert_eq!(
            census("{ let params = c; } app.run(params); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a binding from the entry ends with its block"
        );
        assert_eq!(census("app.run(options.c); assert!(menu(c).is_some());"), [(2, "census")], "a field with the entry's name");
        assert_eq!(census("assert!(app.run::<Mode>(c).is_ok());"), [], "a call with a turbofish");
        assert_eq!(census("assert!(menu::<Mode>(c).is_some());"), [(2, "census")], "an entry-only call with a turbofish");
        assert_eq!(census("assert!(render(c, -offset).is_ok());"), [], "a negated variable is another input");
        assert_eq!(census("assert!(render(c, -2).is_ok());"), [(2, "census")], "a negative literal is not");
        assert_eq!(
            census("let _ = menu(c).is_some() || { app.run(c).is_ok() }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block on the right of || can be skipped"
        );
        assert_eq!(
            census("let _ = menu(c).is_some() || { foo(); app.run(c).is_ok() }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a semicolon keeps the enclosing ||"
        );
        assert_eq!(census("assert!(menu(c).is_some() && { foo(); app.run(c).is_ok() });"), [], "a semicolon keeps the enclosing &&");
        assert_eq!(
            census("let _ = (menu(c).is_some() || other(c).is_some()) && { app.run(c).is_ok() }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a discarded conjunction can skip the block when its left side is false"
        );
        assert_eq!(census("assert!(menu(c).is_some()); if first || second {} app.run(c);"), [], "an || in a finished if does not skip the call");
        assert_eq!(
            census("let entry = c; let c = fallback(); let c = entry; assert!(menu(c).is_some()); app.run(c);"),
            [],
            "a name rebound from the entry is the entry again"
        );
        assert_eq!(
            census("let entry = c; let c = fallback(); { let c = entry; } assert!(menu(entry).is_some()); app.run(c);"),
            [(2, "census")],
            "an inner entry binding does not end the outer fallback binding"
        );
        assert_eq!(
            census("let entry = c; let c = fallback(); { let c = entry; app.run(c); } assert!(menu(entry).is_some());"),
            [],
            "the inner entry binding is live inside its block"
        );
        assert_eq!(
            census("let Row { c: other } = fallback(); assert!(menu(c).is_some()); app.run(c);"),
            [],
            "a field label does not rebind the entry"
        );
        let receiver = "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(k.parse(), k);\n    }\n}\n";
        assert_eq!(census_in(receiver), [(2, "census")], "a round trip with the entry as receiver");
        let fixed = "#[test]\nfn t() {\n    for k in KEYS {\n        assert_eq!(registry.lookup(\"baseline\"), k);\n    }\n}\n";
        assert_eq!(census_in(fixed), [], "a lookup of a fixed key");
    }

    #[test]
    fn census_follows_conditions_and_scopes_around_the_call() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let _ = false && app.run(c).is_ok(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a discarded conjunction can skip the call"
        );
        assert_eq!(
            census("let ok = ready && app.run(c).is_ok(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a bound conjunction can skip the call"
        );
        assert_eq!(census("debug_assert!(menu(c).is_some() && app.run(c).is_ok());"), [], "an asserted conjunction requires the call");
        assert_eq!(
            census("assert!(other(c).is_some() && app.run(c).is_ok() || menu(c).is_some());"),
            [(2, "census")],
            "an || after the conjunction lets the assertion pass without it"
        );
        assert_eq!(census("let _ = &&app.run(c); assert!(menu(c).is_some());"), [], "a double borrow does not short-circuit the call");
        assert_eq!(
            census("let run = || app.run(c); assert!(menu(c).is_some() || run().is_ok());"),
            [(2, "census")],
            "a closure invocation after || can be skipped"
        );
        assert_eq!(
            census("let run = || { app.run(c) }; assert!(menu(c).is_some() || run().is_ok());"),
            [(2, "census")],
            "a block closure invocation after || can be skipped"
        );
        assert_eq!(census("let run = || app.run(c); assert!(run().is_ok());"), [], "a closure invocation required by the assertion runs");
        assert_eq!(
            census("let run = || app.run(c); other.run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a method of the same name does not call the closure"
        );
        assert_eq!(
            census("let run = || app.run(c).and(run()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a recursive closure does not establish that its body runs"
        );
        assert_eq!(census("if false { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "an if can skip the call");
        assert_eq!(census("if flag {} else { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "an else can skip the call");
        assert_eq!(
            census("match flag { true => { app.run(c); }, false => {} } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a match arm can skip the call"
        );
        assert_eq!(census("while flag { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "a while can skip the call");
        assert_eq!(census("let entry = c; { let c = entry; app.run(c); } assert!(menu(c).is_some());"), [], "a plain block runs");
        assert_eq!(census("for c in defaults() { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "a nested loop shadows the entry");
        assert_eq!(census("for c in app.defaults(c) { app.run(c); } assert!(menu(c).is_some());"), [], "the loop source reads the outer entry");
        assert_eq!(
            census("for c in defaults() { let params = c; app.run(params); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a nested binding stays shadowed through aliases"
        );
        assert_eq!(census("for c in defaults() {} app.run(c); assert!(menu(c).is_some());"), [], "the nested loop's shadow ends with its body");
        assert_eq!(census("for x in 0..3 { app.run(c, x); } assert!(menu(c).is_some());"), [], "a nested loop body runs the call");
        assert_eq!(
            census("let run = |c| app.run(c); run(default()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a closure parameter shadows the entry"
        );
        assert_eq!(
            census("let run = |other| app.run(c); run(default()); assert!(menu(c).is_some());"),
            [],
            "another closure parameter keeps the entry"
        );
        assert_eq!(
            census("let run = |c| { app.run(c); }; run(default()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block closure parameter shadows the entry"
        );
        assert_eq!(
            census("let run = |other| { app.run(c); }; run(default()); assert!(menu(c).is_some());"),
            [],
            "a called block closure keeps its capture"
        );
    }

    #[test]
    fn a_test_body_passed_to_a_wrapper_counts_as_its_check() {
        let src = "fn keeping(test: fn()) {\n    test();\n}\nfn body() {\n    assert_eq!(f(), 1);\n}\n#[test]\nfn t() {\n    keeping(body);\n}\n";
        let ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), src.to_owned())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", src, &ctx), []);
        let wrapper = src.replace("    keeping(body);", "    wrapper();") + "fn wrapper() {\n    keeping(body);\n}\n";
        let wrapper_ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), wrapper.clone())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", &wrapper, &wrapper_ctx), []);
        let shadowed_wrapper = wrapper.replace("    keeping(body);", "    let body = || {};\n    keeping(body);");
        let shadowed_wrapper_ctx =
            Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), shadowed_wrapper.clone())]), ..Ctx::default() };
        assert_eq!(
            hits_in("crates/x/src/tests.rs", &shadowed_wrapper, &shadowed_wrapper_ctx),
            [(8, "no-assertion")],
            "a local binding in a wrapper shadows the asserting helper"
        );
        let shadowed = src.replace("    keeping(body);", "    let body = || {};\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &shadowed, &ctx), [(8, "no-assertion")], "a local binding shadows the asserting helper");
        let destructured = src.replace("    keeping(body);", "    let (body,) = (|| {},);\n    keeping(body);");
        assert_eq!(
            hits_in("crates/x/src/tests.rs", &destructured, &ctx),
            [(8, "no-assertion")],
            "a destructured binding shadows the asserting helper"
        );
        let closure = src.replace("    keeping(body);", "    keeping(|body| keeping(body));");
        assert_eq!(hits_in("crates/x/src/tests.rs", &closure, &ctx), [(8, "no-assertion")], "a closure parameter shadows the asserting helper");
        let block_closure = src.replace("    keeping(body);", "    let _cb = |body: fn()| { drop(body); };\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &block_closure, &ctx), [], "a closure parameter's scope ends with the closure");
        let expr_closure = src.replace("    keeping(body);", "    let _cb = |body: fn()| drop(body);\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &expr_closure, &ctx), [], "an expression closure's scope ends at its semicolon");
        let inner = src.replace("    keeping(body);", "    let _cb = |body: fn()| { keeping(body); };");
        assert_eq!(hits_in("crates/x/src/tests.rs", &inner, &ctx), [(8, "no-assertion")], "the parameter inside its closure");
        let parameter = src.replace("fn t()", "fn t(body: fn())");
        assert_eq!(hits_in("crates/x/src/tests.rs", &parameter, &ctx), [(8, "no-assertion")], "a function parameter shadows the asserting helper");
        let later = src.replace("    keeping(body);", "    keeping(body);\n    {\n        let body = || {};\n        let _ = body;\n    }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &later, &ctx), [], "a binding in a later block does not reach the call");
        let after = src.replace("    keeping(body);", "    keeping(body);\n    let body = || {};\n    let _ = body;");
        assert_eq!(hits_in("crates/x/src/tests.rs", &after, &ctx), [], "a binding after the call");
        let looped = src.replace("    keeping(body);", "    for body in [|| {}] {\n        keeping(body);\n    }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &looped, &ctx), [(8, "no-assertion")], "a loop pattern shadows the helper in the loop body");
        let after_loop = src.replace("    keeping(body);", "    for body in [|| {}] {\n        let _ = body;\n    }\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &after_loop, &ctx), [], "the helper after the loop");
        let block_source = src.replace("    keeping(body);", "    for body in { [noop as fn()] } {\n        keeping(body);\n    }");
        assert_eq!(
            hits_in("crates/x/src/tests.rs", &block_source, &ctx),
            [(8, "no-assertion")],
            "a loop over a block expression shadows the helper in the loop body"
        );
        let in_source = src.replace("    keeping(body);", "    for body in { keeping(body); [noop as fn()] } {\n        let _ = body;\n    }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &in_source, &ctx), [], "a loop pattern does not reach the loop's source");
        let unused = src.replace("    keeping(body);", "    let _unused = (body,);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &unused, &ctx), [(8, "no-assertion")], "a tuple that is never called");
        let dropped = src.replace("    keeping(body);", "    (body,);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &dropped, &ctx), [(8, "no-assertion")], "a tuple in a statement of its own");
        let table = src.replace("    keeping(body);", "    let cases = [(\"case\", body)];\n    run(&cases);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &table, &ctx), [], "a table of named cases");
        let accented = src.replace("body", "vérifier");
        let accented_ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), accented.clone())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", &accented, &accented_ctx), [], "a helper with a non-ASCII name");
        let idle = src.replace("assert_eq!(f(), 1);", "f();");
        let ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), idle.clone())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", &idle, &ctx), [(8, "no-assertion")], "a passed body that checks nothing");
    }

    #[test]
    fn a_match_arm_binding_shadows_a_helper_only_in_its_arm() {
        let src = "fn body() { assert_eq!(f(), 1); }\n#[test]\nfn t() {\n    match Some(|| {}) { Some(body) => keeping(body), None => () }\n}\n";
        let ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), src.to_owned())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/src/tests.rs", src, &ctx), [(3, "no-assertion")], "a match-arm pattern shadows the helper");
        let after = src.replace("None => () }", "None => () }\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &after, &ctx), [], "the helper after the match");
        let turbofish = src.replace(
            "match Some(|| {}) { Some(body) => keeping(body), None => () }",
            "let cb = |body: fn()| forward::<u8, u16>(body);\n    cb(|| {});",
        );
        assert_eq!(hits_in("crates/x/src/tests.rs", &turbofish, &ctx), [(3, "no-assertion")], "a turbofish comma does not end the closure");
    }

    #[test]
    fn a_dropped_helper_value_is_not_a_check() {
        let src = "fn keeping(test: fn()) {\n    test();\n}\nfn body() {\n    assert_eq!(f(), 1);\n}\n#[test]\nfn t() {\n    keeping(body);\n}\n";
        let ctx = Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), src.to_owned())]), ..Ctx::default() };
        let stored = src.replace("    keeping(body);", "    let _unused = Some(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &stored, &ctx), [(8, "no-assertion")], "a constructor only stores the helper");
        let boxed = src.replace("    keeping(body);", "    let _ = Box::new(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &boxed, &ctx), [(8, "no-assertion")], "a boxed helper that is dropped");
        let called = src.replace("    keeping(body);", "    let _ = keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &called, &ctx), [], "a call runs even when its result is dropped");
        let dropped = src.replace("    keeping(body);", "    drop(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &dropped, &ctx), [(8, "no-assertion")], "a dropped callback");
        for call in ["std::mem::drop", "mem::drop", "forget", "std::mem::forget", "mem::forget"] {
            let forgotten = src.replace("    keeping(body);", &format!("    {call}(body);"));
            assert_eq!(hits_in("crates/x/src/tests.rs", &forgotten, &ctx), [(8, "no-assertion")], "a discarded callback: {call}");
        }
        for value in ["[body]", "Some(body)"] {
            let dropped = src.replace("    keeping(body);", &format!("    drop({value});"));
            assert_eq!(hits_in("crates/x/src/tests.rs", &dropped, &ctx), [(8, "no-assertion")], "a discarded stored callback: {value}");
        }
        let constructed = src.replace("    keeping(body);", "    run(Some(body));");
        assert_eq!(hits_in("crates/x/src/tests.rs", &constructed, &ctx), [], "a stored callback passed to a call");
        let passed = src.replace("    keeping(body);", "    run(&[body]);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &passed, &ctx), [], "an array passed to a call");
        let array = src.replace("    keeping(body);", "    [body];");
        assert_eq!(hits_in("crates/x/src/tests.rs", &array, &ctx), [(8, "no-assertion")], "a discarded array");
        for value in ["[body]", "[body, other]", "&[body]", "vec![body]"] {
            let passed = src.replace("    keeping(body);", &format!("    run({value});"));
            assert_eq!(hits_in("crates/x/src/tests.rs", &passed, &ctx), [], "an array argument: {value}");
            let kept = src.replace("    keeping(body);", &format!("    let cases = {value};\n    run(cases);"));
            assert_eq!(hits_in("crates/x/src/tests.rs", &kept, &ctx), [], "a kept array: {value}");
            let unused = src.replace("    keeping(body);", &format!("    let _ = {value};"));
            assert_eq!(hits_in("crates/x/src/tests.rs", &unused, &ctx), [(8, "no-assertion")], "an unused array: {value}");
        }
    }

    #[test]
    fn census_follows_block_initializers_argument_guards_and_parameterized_closures() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(census("let result = { verify(c) }; assert!(result.is_ok());"), [], "a block initializer runs its helper");
        assert_eq!(
            census("let _future = async { app.run(c); }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "an unpolled async block does not run its body"
        );
        assert_eq!(
            census("let result = if ready { verify(c) } else { Ok(()) }; assert!(result.is_ok());"),
            [(2, "census")],
            "a conditional initializer can skip its helper"
        );
        assert_eq!(
            census("let _ = false && accept(0, app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an enclosing conjunction survives argument commas"
        );
        assert_eq!(census("let _ = accept(flag || other, app.run(c)); assert!(menu(c).is_some());"), [], "a sibling argument cannot skip the call");
        assert_eq!(
            census("let _ = ready || accept(0, app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an enclosing disjunction survives argument commas"
        );
        assert_eq!(
            census("let _ = ready && accept((flag || other, 0), app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a nested sibling keeps the enclosing guard"
        );
        assert_eq!(
            census("assert!(menu(c).is_some() && accept(0, app.run(c)).is_some());"),
            [],
            "an asserted enclosing conjunction requires the argument"
        );
        assert_eq!(census("let _ = accept(0, { app.run(c) }); assert!(menu(c).is_some());"), [], "an argument block runs");
        assert_eq!(
            census("let _run = |_: ()| app.run(c); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an uncalled typed closure can skip its body"
        );
        assert_eq!(census("let run = |_: ()| app.run(c); assert!(run(()).is_ok());"), [], "an asserted typed closure invocation runs its body");
        assert_eq!(
            census("let run = move |x| app.run(c, x); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an uncalled move closure can skip its body"
        );
        assert_eq!(census("let run = move |x| app.run(c, x); assert!(run(0).is_ok());"), [], "an asserted move closure invocation runs its body");
        assert_eq!(
            census("let run = |_: ()| app.run(c); assert!(menu(c).is_some() || run(()).is_ok());"),
            [(2, "census")],
            "a guarded typed closure invocation can skip its body"
        );
        assert_eq!(
            census("let run = |c: Command| app.run(c); run(default()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a typed closure parameter shadows the entry"
        );
        assert_eq!(
            census("app.run(defaults::c); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a path segment named like the entry does not read it"
        );
        assert_eq!(census("app.run(c); assert!(menu(c).is_some());"), [], "a plain argument reads the entry");
        assert_eq!(census("let input = { prepare(); c }; assert!(render(input, offset).is_ok());"), [], "a block initializer's tail binds the entry");
        assert_eq!(census("assert!(app.run /* note */ (c).is_ok());"), [], "a comment before the arguments keeps the call");
        assert_eq!(
            census("let input = { prepare(); let _ = c; fixed }; assert!(render(input, offset).is_ok()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block initializer binds its tail, not earlier statements"
        );
        assert_eq!(
            census("if let Some(input) = fallback() { prepare(); } menu(c); assert!(render(input, offset).is_ok()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an if let initializer ends at its block"
        );
    }

    #[test]
    fn census_follows_assignments_to_entry_aliases() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let mut input = c; input = fallback(); app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an alias assigned another value no longer holds the entry"
        );
        assert_eq!(
            census("let mut input = c; { input = fallback(); } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in a block outlasts the block"
        );
        assert_eq!(
            census("for mut c in [fallback()] { c = fallback(); } app.run(c); assert!(menu(c).is_some());"),
            [],
            "an assignment to a nested loop binding ends with its scope"
        );
        assert_eq!(
            census("let run = |mut c: Command| { c = fallback(); app.run(c) }; run(default()); app.run(c); assert!(menu(c).is_some());"),
            [],
            "an assignment to a closure parameter ends with its scope"
        );
        assert_eq!(
            census("let mut input = c; for _ in 0..0 { input = fallback(); } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an empty range does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; for _ in 5..=4 { input = fallback(); } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an empty inclusive range does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; for _ in [x; 0] { input = fallback(); } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an array repeated zero times does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; for x in xs { input = fallback(); } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in a loop over an unknown source may end an alias"
        );
        assert_eq!(
            census("let mut input = c; input = fallback(); input = c; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an alias assigned the entry again holds it"
        );
        assert_eq!(
            census("let mut input = fallback(); input = c; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment from the entry makes an alias"
        );
        assert_eq!(
            census("let mut input = fallback(); input = { menu(c); fallback() }; app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assigned block gives the value of its tail"
        );
        assert_eq!(
            census("let mut input = fallback(); let _saved = || { input = c; }; app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in an uncalled closure does not make an alias"
        );
        assert_eq!(
            census("let mut input = c; let _saved = || { input = fallback(); }; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an uncalled closure does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; { let _future = async { input = fallback(); }; } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an unpolled async block does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; let _future = async move { input = fallback(); }; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in an unpolled async move block does not end an alias"
        );
        assert_eq!(
            census("let mut input = fallback(); if ready { input = c; } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment that may be skipped does not make an alias"
        );
        assert_eq!(
            census("let mut input = c; let mut run = move || { input = fallback(); }; run(); app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment to a move capture leaves the outer alias unchanged"
        );
        assert_eq!(
            census("let mut input = fallback(); { input = c } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment that ends a block without a semicolon makes an alias there"
        );
        assert_eq!(
            census("let mut input = fallback(); { input = c; } app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment that ends with a semicolon in a block makes an alias"
        );
        assert_eq!(
            census("let run = move || { let mut input = c; input = fallback(); app.run(input); }; run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment to a binding declared in a move closure ends its alias"
        );
        assert_eq!(
            census("let mut input = c; let _saved = Some(|| { input = fallback(); }); app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in a closure stored in a call argument does not end an alias"
        );
        assert_eq!(
            census("let mut input = c; let _ = Some(input).map(|_| { input = fallback(); }); app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in a closure passed to a call that may run it ends an alias"
        );
        assert_eq!(
            census("let mut input = c; { let _guard = RunOnDrop(|| { input = fallback(); }); } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in a closure kept by another type, which may run it, ends an alias"
        );
    }

    #[test]
    fn census_reads_labels_radixes_paths_and_let_names() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(census("for _ in 0x0..0x1 { app.run(c); } assert!(menu(c).is_some());"), [], "a hex range with one item runs its body");
        assert_eq!(
            census("'inner: for _ in 0..0 { app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a labeled empty loop does not run its body"
        );
        assert_eq!(
            census("'inner : for _ in 0..0 { app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a label with a space before its colon"
        );
        assert_eq!(census("'été: for _ in 0..0 { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "a label with non-ASCII letters");
        assert_eq!(
            census("let(_run) = || { app.run(c); }; _run(); assert!(menu(c).is_some());"),
            [],
            "a let with no space before its pattern binds a closure that is called"
        );
        assert_eq!(
            census("let run = async || app.run(c); block_on((run())); assert!(menu(c).is_some());"),
            [],
            "a future in grouping parentheses passed to block_on runs"
        );
        assert_eq!(
            census("let run = async || app.run(c); déblock_on((run())); discard‿block_on((run())); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a callee whose non-ASCII name ends in block_on does not run the future"
        );
        assert_eq!(
            census("let\u{85}run = || app.run(c); run(); assert!(menu(c).is_some());"),
            [],
            "Unicode whitespace after let separates the pattern"
        );
        assert_eq!(
            census("let run = async || app.run(c);\u{85}block_on(run()); assert!(menu(c).is_some());"),
            [],
            "Unicode whitespace before block_on"
        );
        assert_eq!(
            census("let run = || app.run(c); other::run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a path call does not call the local closure"
        );
        assert_eq!(
            census("let run = async || app.run(c); discard_block_on(run()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a callee that only ends in block_on does not run the future"
        );
        assert_eq!(
            census("let run = async || app.run(c); block_on (run()); assert!(menu(c).is_some());"),
            [],
            "block_on with a space before its parenthesis runs the future"
        );
        assert_eq!(census("for _ in &[1] { app.run(c); } assert!(menu(c).is_some());"), [], "a borrowed array literal with one item runs its body");
        assert_eq!(census("'inner: for _ in (&[1]) { app.run(c); } assert!(menu(c).is_some());"), [], "a parenthesized borrowed array runs its body");
        assert_eq!(
            census("for _ in &[1] { if skip { continue; } app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "an earlier continue may skip the call"
        );
        assert_eq!(
            census("'outer: for _ in 0..3 { for _ in 0..1 { continue 'outer; } app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a labeled continue in a nested loop may skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { for _ in 0..2 { if skip { continue; } } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue that targets a nested loop does not skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { for _ in (0..2).filter(|_| { true }) { continue; } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a nested loop with a block in its head holds its continue"
        );
        assert_eq!(
            census("'outer: for _ in 0..3 { 'outer: for _ in 0..1 { continue 'outer; } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a labeled continue targets the nearest loop with that label"
        );
        assert_eq!(
            census("for _ in &[1] { let _k = stringify!(continue); let r#continue = 1; app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue token in a macro or a raw identifier does not skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { let _k = stringify!({ continue; }); app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue statement inside a macro's tokens does not skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { let _k = vec![{ if skip { continue; } 0 }]; app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a continue in a macro argument that runs may skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { continue; app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a continue at the start of the loop body skips the call"
        );
        assert_eq!(
            census("block_on(((async || app.run(c))())); assert!(menu(c).is_some());"),
            [],
            "an inline async closure call in grouping parentheses passed to block_on runs"
        );
        assert_eq!(
            census("discard_block_on(((async || app.run(c))())); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an inline async closure call passed to a callee that only ends in block_on does not run"
        );
        assert_eq!(
            census("let run = async || app.run(c); block_on(run().into_stream().take(0).count()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a future that is only part of block_on's argument may never be polled"
        );
        assert_eq!(census("let inlet_fn =|| { app.run(c); }; inlet_fn(); assert!(menu(c).is_some());"), [], "a closure name that contains let");
        assert_eq!(
            census("let mut input = c; let _saved = Some(|| { input = fallback(); },); app.run(input); assert!(menu(c).is_some());"),
            [],
            "a stored closure with a trailing comma never runs"
        );
    }

    #[test]
    fn census_ignores_a_continue_in_a_nested_loop_that_never_runs() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("'outer: for _ in &[1] { for _ in 0..0 { continue 'outer; } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a labeled continue in a nested loop that never runs does not skip the call"
        );
        assert_eq!(
            census("'outer: for _ in &[1] { for _ in 0..1 { continue 'outer; } app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a labeled continue in a nested loop that runs skips the call"
        );
        assert_eq!(
            census("'outer: for _ in &[1] { let _ = for _ in 0..0 { continue 'outer; }; app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a labeled continue in an initializer loop that never runs does not skip the call"
        );
        assert_eq!(
            census("'outer: for _ in &[1] { let _ = for _ in 0..1 { continue 'outer; }; app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a labeled continue in an initializer loop that runs skips the call"
        );
    }

    #[test]
    fn census_counts_a_continue_used_as_an_expression() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("for _ in &[1] { let _: () = continue; app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a continue as an initializer skips the call"
        );
        assert_eq!(
            census("for _ in &[1] { let _ = (continue); app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a continue in parentheses skips the call"
        );
        assert_eq!(
            census("for _ in &[1] { let _k = stringify!(continue); let _v = r#continue == 1; app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue token in a macro or a raw identifier still does not skip the call"
        );
        assert_eq!(
            census("for _ in &[1] { let _ = (for _ in 0..1 { let _: () = continue; }); app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue in a grouped nested loop targets that loop"
        );
        assert_eq!(
            census("for _ in &[1] { macro_rules! m { (continue) => {}; } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue token in a named macro definition's matcher does not skip the call"
        );
    }

    #[test]
    fn census_needs_evidence_that_the_call_runs_on_the_entry() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(census("for _ in 0..0 { app.run(c); } assert!(menu(c).is_some());"), [(2, "census")], "an empty range never runs its body");
        assert_eq!(census("for x in xs { app.run(c, x); } assert!(menu(c).is_some());"), [(2, "census")], "a source that may be empty");
        assert_eq!(census("for x in 0..=0 { app.run(c, x); } assert!(menu(c).is_some());"), [], "an inclusive range with one value runs");
        assert_eq!(census("for x in [1, 2] { app.run(c, x); } assert!(menu(c).is_some());"), [], "a nonempty array literal runs");
        assert_eq!(
            census("let _ = ready || accept({ 0 }, app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block in an earlier argument keeps the enclosing ||"
        );
        assert_eq!(
            census("let _ = accept({ 0 }, app.run(c)); assert!(menu(c).is_some());"),
            [],
            "a block in an earlier argument does not skip the call"
        );
    }

    #[test]
    fn census_needs_evidence_that_a_closure_or_conjunction_runs_the_call() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let run = async || app.run(c); let _future = run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "calling an async closure only makes a future"
        );
        assert_eq!(
            census("let run = async move || app.run(c); let _future = run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "calling an async move closure only makes a future"
        );
        assert_eq!(
            census("let run = async || { app.run(c) }; let _future = run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "calling a block-bodied async closure only makes a future"
        );
        assert_eq!(census("let run = async || app.run(c); assert!(run().await.is_ok());"), [], "an awaited async closure runs");
        assert_eq!(census("let run = async || { app.run(c) }; assert!(run().await.is_ok());"), [], "an awaited block-bodied async closure runs");
        assert_eq!(census("let _saved = Some(|| app.run(c)); assert!(menu(c).is_some());"), [(2, "census")], "a stored closure is not called");
        assert_eq!(census("let run = (|| app.run(c)); run(); assert!(menu(c).is_some());"), [], "a called parenthesized closure runs");
        assert_eq!(
            census("let _run = (|| app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an uncalled parenthesized closure does not run"
        );
        assert_eq!(census("let _ = (|| app.run(c))(); assert!(menu(c).is_some());"), [], "a closure called where it is written runs");
        assert_eq!(
            census("let _ = (|| { prepare(); app.run(c) })(); assert!(menu(c).is_some());"),
            [],
            "a block closure called where it is written runs"
        );
        assert_eq!(
            census("let _future = (async || app.run(c))(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an async closure called where it is written only makes a future"
        );
        assert_eq!(census("assert!((async || app.run(c))().await.is_ok());"), [], "an awaited async closure called where it is written runs");
        assert_eq!(
            census("let _ = block_on((async || app.run(c))()); assert!(menu(c).is_some());"),
            [],
            "an async closure called where it is written and passed to block_on runs"
        );
        assert_eq!(
            census("let _ = block_on((async || app.run(c))(),); assert!(menu(c).is_some());"),
            [],
            "a trailing comma after the future passed to block_on"
        );
        assert_eq!(
            census("let _ = wrap((async || app.run(c))()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an async closure called where it is written and passed to another call does not run"
        );
        assert_eq!(
            census("let _saved = || block_on((async || app.run(c))()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "block_on in an uncalled closure does not run the async closure"
        );
        assert_eq!(
            census("let _saved = Some(|| { app.run(c) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a stored block closure is not called"
        );
        assert_eq!(
            census("let _saved = Some(|| { prepare(); app.run(c) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a later statement of a stored block closure is not run"
        );
        assert_eq!(census("let _ = || { prepare(); app.run(c) }; assert!(menu(c).is_some());"), [(2, "census")], "a dropped closure is not called");
        assert_eq!(
            census("let _ = ready || { prepare(); app.run(c) }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "an || before a block can skip it"
        );
        assert_eq!(
            census("let _ = ready && { prepare(); app.run(c) }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "an && before a block can skip it"
        );
        assert_eq!(
            census("let run = || app.run(c); let run = || (); run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a shadowing closure takes the call"
        );
        assert_eq!(
            census("let run = || { app.run(c) }; let run = || (); run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a shadowing closure takes the call of a block closure"
        );
        assert_eq!(census("let run = || app.run(c); run(); assert!(menu(c).is_some());"), [], "a closure called without shadowing runs");
        assert_eq!(
            census("let run = || app.run(c); let run = run(); assert!(menu(c).is_some());"),
            [],
            "a shadowing initializer still calls the earlier closure"
        );
        assert_eq!(
            census("let run = || app.run(c); { let run = || (); } run(); assert!(menu(c).is_some());"),
            [],
            "a shadowing closure ends with its block"
        );
        assert_eq!(
            census("assert!((menu(c).is_some() && app.run(c).is_ok()) && other(c).is_some());"),
            [],
            "a conjunction inside a required conjunction runs"
        );
        assert_eq!(
            census("assert!((menu(c).is_some() && app.run(c).is_ok()) || other(c).is_some());"),
            [(2, "census")],
            "a conjunction on one side of || can be bypassed"
        );
    }

    #[test]
    fn census_leaves_out_loops_that_feed_the_entry_into_a_computation() {
        let census = |src: &str| hits(src).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        let run = "#[test]\nfn t() {\n    let mut app = app();\n    for k in Kind::ALL {\n        assert!(app.session.execute(CMD, &json!({\"way\": k})).is_ok());\n    }\n}\n";
        assert_eq!(census(run), [], "a command run for each entry");
        let split = "#[test]\nfn t() {\n    let mut app = app();\n    for k in Kind::ALL {\n        assert!(app\n            .run(k)\n            .is_ok());\n    }\n}\n";
        assert_eq!(census(split), [], "a chain split over lines keeps its receiver");
        let rendered = "#[test]\nfn t() {\n    let d = doc();\n    for level in Level::ALL {\n        let ps = export(&d, &Options { level, ..opts() });\n        assert!(ps.contains(\"op\"));\n    }\n}\n";
        assert_eq!(census(rendered), [], "a file written for each entry");
        let bound = "#[test]\nfn t() {\n    for (_, kind) in KINDS {\n        let params = json!({\"k\": kind});\n        assert!(validate_params(SCHEMA, &params).is_ok());\n    }\n}\n";
        assert_eq!(census(bound), [], "a value bound from the entry, checked against a schema");
        let lookup = "#[test]\nfn t() {\n    let names = names();\n    for c in COMMANDS {\n        assert!(names.contains(c));\n    }\n}\n";
        assert_eq!(census(lookup), [(2, "census")], "a lookup in other state is still a census");
        let alone = "#[test]\nfn t() {\n    for c in COMMANDS {\n        let m = menu(c);\n        assert!(m.is_some());\n    }\n}\n";
        assert_eq!(census(alone), [(2, "census")], "a call on the entry alone is a lookup");
        let constant =
            "#[test]\nfn t() {\n    for c in COMMANDS {\n        assert!(menu(c, 2, \"x\", r\"y\", b'z', br#\"w\"#).is_some());\n    }\n}\n";
        assert_eq!(census(constant), [(2, "census")], "literal arguments are not other inputs");
        let message = "#[test]\nfn t() {\n    for c in COMMANDS {\n        assert!(menu(c).is_some(), \"{}\", app.describe(c));\n    }\n}\n";
        assert_eq!(census(message), [(2, "census")], "a call in a failure message runs only after a failure");
        let closure = "#[test]\nfn t() {\n    let tree = tree();\n    for p in PLACES {\n        let m = tree.iter().find(|t| t == p).map(|(_, items)| items.len());\n        assert!(m.is_some());\n    }\n}\n";
        assert_eq!(census(closure), [(2, "census")], "a closure passed along a lookup is not another input");
        let registry = "#[test]\nfn t() {\n    let registry = registry();\n    for k in Kind::ALL {\n        assert_eq!(registry.lookup(k.id()), Some(k));\n    }\n}\n";
        assert_eq!(census(registry), [(2, "census")], "a lookup on a table receiver is still a round trip");
        let parsed = "#[test]\nfn t(text: &str) {\n    for u in Unit::ALL {\n        assert!(u.parse(text).is_some());\n    }\n}\n";
        assert_eq!(census(parsed), [], "parsing other input with each entry computes a result");
        let skipped = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        assert!(menu(c).is_some() || app.run(c).is_ok());\n    }\n}\n";
        assert_eq!(census(skipped), [(2, "census")], "a call after || may never run");
        let joined = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        assert!(menu(c).is_some() && app.run(c).is_ok());\n    }\n}\n";
        assert_eq!(census(joined), [], "a call after && runs whenever the assertion passes");
        let grouped = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        assert!((menu(c).is_some() || other(c).is_some()) && app.run(c).is_ok());\n    }\n}\n";
        assert_eq!(census(grouped), [], "an || inside an earlier group does not skip the call");
        let deferred = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        let mut run = || app.run(c);\n        assert!(run().is_ok());\n    }\n}\n";
        assert_eq!(census(deferred), [], "a zero-argument closure feeds the entry into a computation");
        let moved = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        let mut run = move || app.run(c);\n        assert!(run().is_ok());\n    }\n}\n";
        assert_eq!(census(moved), [], "a move closure feeds the entry into a computation");
        let deferred_async = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        let run = async || app.run(c);\n        assert!(block_on(run()).is_ok());\n    }\n}\n";
        assert_eq!(census(deferred_async), [], "an async closure feeds the entry into a computation");
        let sibling = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        let result = (flag || other, app.run(c));\n        assert!(result.1.is_ok());\n    }\n}\n";
        assert_eq!(census(sibling), [], "an || in a sibling tuple element does not skip the call");
    }

    #[test]
    fn census_finds_the_closure_a_call_names() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let _saved = Some(|_: ()| app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a stored closure with parameters is not called"
        );
        assert_eq!(
            census("let _run = |_: fn() -> bool| app.run(c); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an uncalled closure whose parameter has a function type"
        );
        assert_eq!(
            census(
                "let run = |f: fn() -> bool, mut c: Command| { c = fallback(); f() }; run(ok, default()); app.run(c); assert!(menu(c).is_some());"
            ),
            [],
            "a parameter after a function type shadows the entry"
        );
        assert_eq!(
            census("let _ = (|_: ()| app.run(c))(()); assert!(menu(c).is_some());"),
            [],
            "a closure with parameters called where it is written runs"
        );
        assert_eq!(
            census("let run = || (); { let run = || { app.run(c); }; } run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a call after the block calls the outer closure"
        );
        assert_eq!(
            census("let run = || { app.run(c); }; { let run = || (); } run(); assert!(menu(c).is_some());"),
            [],
            "a call after a nested shadow ends calls the outer closure"
        );
        assert_eq!(
            census("let _saved = (|| { app.run(c) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a saved parenthesized block closure does not run its call"
        );
    }

    #[test]
    fn census_follows_writes_in_closures_and_async_blocks() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _pair = (|| (), reset()); app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a call in a sibling tuple element runs the closure it names"
        );
        assert_eq!(
            census("let mut input = c; let _saved = (|| { input = fallback(); }); app.run(input); assert!(menu(c).is_some());"),
            [],
            "a saved parenthesized block closure does not run its assignment"
        );
        assert_eq!(
            census("let mut input = c; let _ = (|| { input = fallback(); })(); app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a parenthesized block closure called in place runs its assignment"
        );
        assert_eq!(
            census("let run = async |mut c: Command| { c = fallback(); }; run(default()).await; app.run(c); assert!(menu(c).is_some());"),
            [],
            "an async closure parameter ends with its scope"
        );
        assert_eq!(
            census("let mut input = c; (async { input = fallback(); }).await; app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an awaited async block has run its assignment"
        );
        assert_eq!(
            census("let mut input = c; async { input = fallback(); }.await; app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an async block awaited without parentheses has run its assignment"
        );
        assert_eq!(
            census("let mut input = c; let _ = block_on(async { input = fallback(); }); app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an async block passed to block_on has run its assignment"
        );
        assert_eq!(
            census("let mut input = c; let _ = discard_block_on(async { input = fallback(); }); app.run(input); assert!(menu(c).is_some());"),
            [],
            "an async block passed to another function does not run its assignment"
        );
        assert_eq!(
            census("let mut input = c; (async move { input = fallback(); }).await; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an awaited async move block assigns its own copy"
        );
        assert_eq!(
            census("let mut input = c; let _f = wrap(async { input = fallback(); }).await; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an async block passed to a call is not awaited where it is written"
        );
        assert_eq!(census("assert!((async { app.run(c) }).await.is_ok());"), [], "an awaited async block runs its call");
        assert_eq!(census("assert!(block_on(async { app.run(c) }).is_ok());"), [], "an async block passed to block_on runs its call");
        assert_eq!(
            census("let _ = ready || async { app.run(c); true }.await; assert!(menu(c).is_some());"),
            [(2, "census")],
            "an || before an awaited async block can skip it"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _saved = || reset(); app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a call in a closure that nothing calls does not run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _ = Some(|| reset()); app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a call in a closure stored in a constructor does not run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _ = ready || { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a call after || may run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; match ready { true => reset(), false => () } app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a call in a match arm may run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _saved = (|| reset()); app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a saved parenthesized closure does not run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _ = (|| reset())(); app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a parenthesized closure called in place runs the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; let _future = async { reset(); }; app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "an unpolled future does not run the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; async { reset(); }.await; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "an async block awaited in place runs the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; (async { reset(); }).await; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a parenthesized async block awaited in place runs the closure it names"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; async move { reset(); }.await; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "an async move block awaited in place runs the capturing closure"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; (async move { reset(); }).await; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a parenthesized async move block awaited in place runs the capturing closure"
        );
        assert_eq!(
            census("let input = c; let input = fallback(); { let mut input = fallback(); input = c; app.run(input); } assert!(menu(c).is_some());"),
            [],
            "an inner binding assigned the entry holds it inside its block"
        );
        assert_eq!(
            census("let input = c; let input = fallback(); { let mut input = fallback(); input = c; } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "the outer binding holds its own value after the block"
        );
        assert_eq!(
            census("let mut input = c; let _ = || { input = fallback(); }; app.run(input); assert!(menu(c).is_some());"),
            [],
            "an assignment in a closure dropped with let _ does not end an alias"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; if ready { reset(); } app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "an assignment in a closure that may be called ends an alias"
        );
        assert_eq!(
            census("let mut input = fallback(); let mut set = || { input = c; }; if ready { set(); } app.run(input); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an assignment in a closure that may be skipped does not make an alias"
        );
    }

    #[test]
    fn census_skips_writes_that_cannot_run_and_async_block_locals() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let _future = async /* deferred */ move { app.run(c); }; assert!(menu(c).is_some());"),
            [(2, "census")],
            "a comment between async and move still marks an unpolled async block"
        );
        assert_eq!(
            census("block_on(async move { let mut input = fallback(); input = c; app.run(input); }); assert!(menu(c).is_some());"),
            [],
            "a write to a local declared inside an async move block makes an alias"
        );
        assert_eq!(
            census("block_on(async { if skip { return; } app.run(c); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return before the call leaves a polled async block without running it"
        );
        assert_eq!(
            census("block_on(async { prepare()?; app.run(c); Ok(()) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a ? before the call can leave a polled async block"
        );
        assert_eq!(
            census("block_on(async { let _f = || { return; }; app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a return in a nested closure does not leave the polled async block"
        );
        assert_eq!(
            census("let run = || { if skip { return; } app.run(c); }; run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return before the call leaves a called closure without running it"
        );
        assert_eq!(
            census("for _ in [1] { if skip { continue; } app.run(c); } assert!(menu(c).is_some());"),
            [(2, "census")],
            "a continue before the call skips it in a nested for body"
        );
        assert_eq!(
            census("for _ in [1] { for _ in [2] { break; } app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a break in an inner loop does not leave the nested for body"
        );
        assert_eq!(
            census("for _ in [1] { prepare()?; app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a ? in a nested for body fails the test instead of skipping the call"
        );
        assert_eq!(
            census("block_on(async { let _ready = || -> bool { return true; }; app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a return in a nested closure with a return type does not leave the async block"
        );
        assert_eq!(
            census("let mut input = c; let mut reset = || { return; input = fallback(); }; reset(); app.run(input); assert!(menu(c).is_some());"),
            [],
            "a write after a return statement in a called closure never runs"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { if skip { return; } input = fallback(); }; reset(); app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a write after a conditional return in a called closure may run"
        );
        assert_eq!(
            census("block_on(async { let _f = || return; app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a return in a nested expression-bodied closure does not leave the async block"
        );
        assert_eq!(
            census("block_on(async { return app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "the operand of a return runs before the return"
        );
        assert_eq!(
            census("block_on(async { let _ = (return, app.run(c)); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a call after a bare return in a tuple is not its operand"
        );
        assert_eq!(
            census("block_on(async { let _ = skip || return; app.run(c); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return after a logical or is not in a closure"
        );
        assert_eq!(
            census("block_on(async { let _ = (|| 1, return); app.run(c); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return after a closure in an earlier tuple element is not in that closure"
        );
        assert_eq!(
            census("block_on(async { prepare() /* why */ ?; app.run(c); Ok(()) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a ? after a comment can leave a polled async block"
        );
        assert_eq!(
            census("block_on(async { prepare() ?; app.run(c); Ok(()) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a ? after whitespace can leave a polled async block"
        );
        assert_eq!(
            census("let mut input = c; block_on(async move { input = fallback(); render(input, offset); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a write to a capture in an async move block replaces the entry inside the block"
        );
        assert_eq!(
            census("let mut input = c; let run = move || { input = fallback(); render(input, offset); }; run(); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a write to a capture in a move closure replaces the entry inside the closure"
        );
        assert_eq!(
            census("let input = c; block_on(async move { render(input, offset); }); assert!(menu(c).is_some());"),
            [],
            "an async move block that renders the captured entry feeds it"
        );
        assert_eq!(
            census("let mut input = c; block_on(async move { input = fallback(); }); render(input, offset); assert!(menu(c).is_some());"),
            [],
            "the outer binding keeps the entry after an async move block writes its copy"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; false && { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a literal false left of && never runs the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; true || { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a literal true left of || never runs the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; ready && { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "an unknown left operand of && may run the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; std::mem::drop(|| reset()); app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a closure passed to drop is never called"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; on_change(|| reset()); app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a closure passed to another callee may be called"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; ready && true || { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a literal true after && is not the whole left operand of ||"
        );
    }

    #[test]
    fn census_skips_writes_behind_literal_guards() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; if false { reset(); } app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a block behind if false never runs the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; if ready { reset(); } app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a block behind an unknown guard may run the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; (false) && { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a parenthesized literal false left of && never runs the reset"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; (ready && true) || { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a parenthesized compound operand is not the literal true"
        );
    }

    #[test]
    fn census_exits_count_match_alternatives_and_skip_stringify() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("block_on(async { match mode { 0 | 1 => return, _ => {} } app.run(c); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return in a match arm with alternatives can leave a polled async block"
        );
        assert_eq!(
            census("block_on(async { let _f = match mode { _ => |_: ()| return }; app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a return in a closure that a match arm yields leaves only that closure"
        );
        assert_eq!(
            census("block_on(async { let _ = stringify!(prepare() ?); app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a ? inside stringify! is not evaluated"
        );
        assert_eq!(
            census("block_on(async { let _ = stringify!(return); app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a return inside stringify! is not evaluated"
        );
        assert_eq!(
            census("for _ in [1] { let _ = stringify!(continue); app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a continue inside stringify! does not skip the call in a nested for body"
        );
        assert_eq!(
            census("block_on(async { return; let _ = stringify!(x); app.run(c); }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a return outside stringify! still leaves the block"
        );
        assert_eq!(
            census("block_on(async { { prepare() }?; app.run(c); Ok(()) }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a ? after a block expression can leave a polled async block"
        );
        assert_eq!(
            census("block_on(async { let _f = || { Some(Some(())) }?; app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a ? after the block body of an expression closure leaves only that closure"
        );
        assert_eq!(
            census("let _ = stringify!(app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a call inside stringify! does not run, so it does not feed the entry"
        );
        assert_eq!(
            census("let _ = stringify!(verify_entry(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an asserting helper inside stringify! does not run"
        );
        assert_eq!(census("verify_entry(c); assert!(menu(c).is_some());"), [], "an asserting helper that runs checks each entry");
        assert_eq!(
            census("let run = |Row { c }| { render(c, offset); }; run(fallback()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a struct pattern in closure parameters shadows the entry"
        );
        assert_eq!(
            census("let run = |Row { c: other }| { render(c, other); }; run(fallback()); assert!(menu(c).is_some());"),
            [],
            "a field label in a closure's struct pattern binds the name after it, not the entry"
        );
        assert_eq!(
            census("let run = |c::Row { offset }| { render(c, offset); }; run(fallback()); assert!(menu(c).is_some());"),
            [],
            "a path segment in a closure's struct pattern does not bind the name"
        );
        assert_eq!(
            census("let run = |Outer { row: Row { c } }| { render(c, offset); }; run(fallback()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a nested struct pattern in closure parameters shadows the entry"
        );
        assert_eq!(
            census("let run = |c: Command| -> Result<(), Error> { render(c, offset); Ok(()) }; run(fallback()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a closure parameter shadows the entry through an explicit return type"
        );
        assert_eq!(
            census("let _ = stringify /* note */ !(verify_entry(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "whitespace between stringify and its ! still leaves the arguments unevaluated"
        );
        assert_eq!(
            census("block_on(async { let r#return = 0; consume(r#return); app.run(c); }); assert!(menu(c).is_some());"),
            [],
            "a raw identifier r#return is not an exit"
        );
        assert_eq!(
            census("(async { app.run(c); }). /* poll */ await; assert!(menu(c).is_some());"),
            [],
            "an await after a masked comment polls the block"
        );
        assert_eq!(
            census("block_on(async { let _saved = || -> () { prepare(); app.run(c); }; }); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an uncalled closure with a return type does not run its body"
        );
        assert_eq!(
            census("let _saved = || -> () {}; { app.run(c); } assert!(menu(c).is_some());"),
            [],
            "a block after an uncalled closure with a return type is not its body"
        );
        assert_eq!(
            census("let run = |c: Command| -> [u8; { 1 }] { render(c, offset); [0] }; run(fallback()); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a brace inside a closure's return type does not end the parameter's shadow"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; false && ready || { reset(); true }; app.run(input); assert!(menu(c).is_some());"
            ),
            [(2, "census")],
            "a literal false left of && guards only its own operand, not the || alternative"
        );
        assert_eq!(
            census(
                "let mut input = c; let mut reset = || { input = fallback(); }; false && (ready || { reset(); true }); app.run(input); assert!(menu(c).is_some());"
            ),
            [],
            "a literal false left of && still guards a group that holds the || alternative"
        );
    }

    #[test]
    fn census_keeps_guards_around_nested_arguments() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(
            census("let _ = ready || accept({ 0 }, wrap(app.run(c))); assert!(menu(c).is_some());"),
            [(2, "census")],
            "a block in an earlier argument keeps the enclosing || around a nested call"
        );
        assert_eq!(
            census("let _ = accept({ 0 }, wrap(app.run(c))); assert!(menu(c).is_some());"),
            [],
            "a block in an earlier argument does not skip a nested call"
        );
        assert_eq!(
            census("{ { 0 }; prepare(); } let _ = ready || wrap(app.run(c)); assert!(menu(c).is_some());"),
            [(2, "census")],
            "an earlier statement's block does not hide the ||"
        );
    }

    #[test]
    fn census_keeps_diagnostics_for_fixed_range_arguments() {
        for range in ["1..4", "1..=4", "-4..-1", "1..(2 + 2)"] {
            let src =
                format!("#[test]\nfn t() {{\n    for k in Kind::ALL {{\n        assert_eq!(Kind::from_id(k.id(), {range}), Some(k));\n    }}\n}}\n");
            assert_eq!(only("census", &src), [(2, "census")], "{range}");
        }
        for range in ["1..limit", "1..=limit", "start..4", "1..(limit + 2)"] {
            let src =
                format!("#[test]\nfn t() {{\n    for k in Kind::ALL {{\n        assert_eq!(Kind::from_id(k.id(), {range}), Some(k));\n    }}\n}}\n");
            assert_eq!(only("census", &src), [], "{range}");
        }
    }

    #[test]
    fn a_pin_counts_only_when_its_assertion_runs_and_no_alias_changes_the_source() {
        let pinned = "#[test]\nfn t() {\n    let got: Vec<u32> = r.items().iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1, 2]);\n    assert!(r.items().iter().all(|j| j.ok));\n}\n";
        for assertion in ["std::assert_eq!(got, vec![1, 2]);", "core::assert_eq!(got, vec![1, 2]);"] {
            let qualified = pinned.replace("assert_eq!(got, vec![1, 2]);", assertion);
            assert_eq!(hits(&qualified), [], "{assertion}");
        }
        for assertion in [
            "let _check = || assert_eq!(got, vec![1]);",
            "if ready { assert_eq!(got, vec![1]); }",
            "match ready { true => assert_eq!(got, vec![1]), false => () }",
            "while ready { assert_eq!(got, vec![1]); }",
            "for _ in rounds { assert_eq!(got, vec![1]); }",
        ] {
            let conditional = pinned.replace("assert_eq!(got, vec![1, 2]);", assertion);
            assert_eq!(only("all-unguarded", &conditional), [(5, "all-unguarded")], "{assertion}");
        }
        let block = pinned.replace("assert_eq!(got, vec![1, 2]);", "{ { assert_eq!(got, vec![1]); } }");
        assert_eq!(hits(&block), [], "a plain nested block runs its assertion");
        let after_branch = pinned.replace("    assert_eq!(got", "    if ready {} else {}\n    assert_eq!(got");
        assert_eq!(hits(&after_branch), [], "an earlier branch does not contain the pinning assertion");
        for change in ["let items = r.items(); items.clear();", "let (items,) = (r.items(),); items.clear();", "clear(r.items());"] {
            let aliased = pinned.replace("    assert!(r.items()", &format!("    {change}\n    assert!(r.items()"));
            assert_eq!(only("all-unguarded", &aliased), [(6, "all-unguarded")], "{change}");
        }
        let read = pinned.replace("    assert!(r.items()", "    r.items();\n    assert!(r.items()");
        assert_eq!(hits(&read), [], "a standalone getter read preserves the pinned source");
    }

    #[test]
    fn all_over_a_literal_range_or_a_pinned_source_is_guarded() {
        let range = "#[test]\nfn t() {\n    assert!((0..3).all(|i| a[i] == b[i]));\n}\n";
        assert_eq!(hits(range), []);
        assert_eq!(hits(&range.replace("(0..3)", "(0..n)")), [(3, "all-unguarded")], "a range whose end the test does not show");
        let pinned = "#[test]\nfn t() {\n    let got: Vec<u32> = r.items().iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1, 2]);\n    assert!(r.items().iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(pinned), []);
        assert_eq!(hits(&pinned.replace("vec![1, 2]", "vec![]")), [(5, "all-unguarded")], "pinned to an empty list");
        assert_eq!(hits(&pinned.replace("= r.items()", "= other.items()")), [(5, "all-unguarded")], "a list made from another receiver");
        let shadowed = "#[test]\nfn t() {\n    let got = f();\n    assert_eq!(got, vec![1]);\n    let got: Vec<u32> = r.items().iter().map(|j| j.n).collect();\n    assert!(r.items().iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(shadowed), [(6, "all-unguarded")], "the pinned binding is not the one made from the receiver");
        let cleared = pinned.replace("    assert!(r.items()", "    r.clear();\n    assert!(r.items()");
        assert_eq!(hits(&cleared), [(6, "all-unguarded")], "the receiver changed after the assertion");
        let cleared_items = pinned.replace("    assert!(r.items()", "    r.items().clear();\n    assert!(r.items()");
        assert_eq!(hits(&cleared_items), [(6, "all-unguarded")], "the receiver's items changed after the assertion");
        let early = pinned.replace("    assert_eq!(got", "    r.clear();\n    assert_eq!(got");
        assert_eq!(hits(&early), [(6, "all-unguarded")], "the receiver changed between the binding and the assertion");
        let taken = pinned.replace("    assert!(r.items()", "    assert!(r.take_items().is_some());\n    assert!(r.items()");
        assert_eq!(hits(&taken), [(6, "all-unguarded")], "an assertion changes the receiver after the pinning assertion");
        let reset = pinned.replace("    assert!(r.items()", "    reset(&r);\n    assert!(r.items()");
        assert_eq!(hits(&reset), [(6, "all-unguarded")], "a shared borrow passed to a call may change interior-mutable items");
        let bound = pinned.replace("    assert!(r.items()", "    let n = count(&r);\n    assert!(r.items()");
        assert_eq!(hits(&bound), [(6, "all-unguarded")], "a call whose result is bound may still change interior-mutable items");
        let asserted = pinned.replace("    assert!(r.items()", "    assert!(count(&r) > 0);\n    assert!(r.items()");
        assert_eq!(hits(&asserted), [], "a shared borrow read in an assertion");
        let counted = pinned.replace("    assert!(r.items()", "    assert_eq!(r.unhandled_rejection_count(), 2);\n    assert!(r.items()");
        assert_eq!(hits(&counted), [], "a count getter preserves the pinned source");
        let chained = pinned.replace(".map(|j| j.n)", ".map(|j| j.n).chain([1])");
        assert_eq!(hits(&chained), [(5, "all-unguarded")], "a list that is not empty without the receiver's items");
        let reassigned = pinned.replace("    assert_eq!(got", "    got = vec![1, 2];\n    assert_eq!(got");
        assert_eq!(hits(&reassigned), [(6, "all-unguarded")], "the snapshot was replaced before the assertion");
        let pushed = pinned.replace("    assert_eq!(got", "    got.push(1);\n    assert_eq!(got");
        assert_eq!(hits(&pushed), [(6, "all-unguarded")], "the snapshot changed before the assertion");
        let read_first = pinned.replace("    assert_eq!(got", "    let _ = got.len();\n    assert_eq!(got");
        assert_eq!(hits(&read_first), [], "a read of the snapshot before the assertion");
        let word = "#[test]\nfn t() {\n    let plain = word();\n    assert_eq!(gaps(&plain), [0.0, 0.0]);\n    let gaps = gaps(&plain);\n    assert!(gaps.iter().all(|g| g.abs() < 1e-6));\n}\n";
        assert_eq!(hits(word), []);
        assert_eq!(hits(&word.replace("gaps(&plain), [", "gaps(&other), [")), [(6, "all-unguarded")], "a literal about another value");
        assert_eq!(hits(&word.replace("gaps(&plain), [", "ids(&plain), [")), [(6, "all-unguarded")], "a literal about another call on the value");
        let emptied = word.replace("    let gaps = gaps(&plain);\n", "    let mut gaps = gaps(&plain);\n    gaps.clear();\n");
        assert_eq!(hits(&emptied), [(7, "all-unguarded")], "a receiver that may change after its binding");
        let rebound = word.replace("    assert_eq!(gaps(&plain), [0.0, 0.0]);\n", "").replace(
            "    let gaps = gaps(&plain);",
            "    let gaps = gaps(&plain);\n    let plain = other();\n    assert_eq!(gaps(&plain), [0.0, 0.0]);",
        );
        assert_eq!(hits(&rebound), [(7, "all-unguarded")], "the assertion reads a later binding of the source");
    }

    #[test]
    fn all_over_every_row_of_a_constant_table_is_guarded() {
        let src = "const TABLE: [u8; 2] = [1, 2];\nfn reasons(app: &App, key: u8) -> Vec<Option<u8>> {\n    TABLE.iter().map(|r| app.reason(r, key)).collect()\n}\n#[test]\nfn t() {\n    let app = App::new();\n    assert!(reasons(&app, 2).iter().all(|r| r.is_none()));\n}\n";
        assert_eq!(hits(src), []);
        let shadowed = src.replace("    assert!", "    let reasons = |_: &App, _: u8| Vec::<Option<u8>>::new();\n    assert!");
        assert_eq!(hits(&shadowed), [(9, "all-unguarded")], "a local binding shadows the file's function");
        let twice = format!("{src}mod other {{\n    fn reasons(_: &App, _: u8) -> Vec<Option<u8>> {{\n        Vec::new()\n    }}\n}}\n");
        assert_eq!(hits(&twice), [(8, "all-unguarded")], "another module defines a function of the same name");
        let keyed = src.replace(".map(|r|", ".filter(|r| **r == key).map(|r|");
        assert_eq!(hits(&keyed), [(8, "all-unguarded")], "a filter on a plain value may drop every row");
        let state = src.replace(".map(|r|", ".filter(|r| app.has(r)).map(|r|");
        assert_eq!(hits(&state), [(8, "all-unguarded")], "a filter on the state the test builds");
        let empty = src.replace("[u8; 2] = [1, 2]", "[u8; 0] = []");
        assert_eq!(hits(&empty), [(8, "all-unguarded")], "an empty table");
        let elsewhere = src.replace("const TABLE: [u8; 2] = [1, 2];\n", "");
        assert_eq!(hits(&elsewhere), [(7, "all-unguarded")], "a table whose length the file does not show");
        let map_while = src.replace(".map(|r| app.reason(r, key))", ".map_while(|r| app.reason(r, key))");
        assert_eq!(hits(&map_while), [(8, "all-unguarded")], "another step that drops rows");
        let optional = src
            .replace("-> Vec<Option<u8>>", "-> Option<Vec<Option<u8>>>")
            .replace(".map(|r| app.reason(r, key))", ".map(|r| Some(app.reason(r, key)))")
            .replace(".all(|r| r.is_none())", ".all(|r| r.len() == 1)");
        assert_eq!(hits(&optional), [(8, "all-unguarded")], "collecting into an option can discard every row");
    }

    #[test]
    fn an_ignored_diagnostic_that_prints_needs_no_assertion() {
        let diagnostic = "#[test]\n#[ignore = \"manual timing\"]\nfn t() {\n    let n = f();\n    eprintln!(\"{n:?}\");\n}\n";
        assert_eq!(hits(diagnostic), []);
        assert_eq!(hits(&diagnostic.replace("    eprintln!(\"{n:?}\");\n", "")), [(3, "no-assertion")], "an ignored test that prints nothing");
        assert_eq!(hits(&diagnostic.replace("#[ignore = \"manual timing\"]\n", "")), [(2, "no-assertion")], "a test that runs and only prints");
        assert_eq!(hits(&diagnostic.replace("#[ignore", "#[ ignore")), [], "whitespace after the attribute's bracket");
        assert_eq!(
            hits(&diagnostic.replace("#[ignore = \"manual timing\"]", "#[ ignore = \" \"]")),
            [(2, "ignore-without-reason"), (3, "no-assertion")],
            "a blank reason after whitespace"
        );
        assert_eq!(hits("#[test]\n# [ ignore ]\nfn t() {\n    assert!(f());\n}\n"), [(2, "ignore-without-reason")], "no reason, with whitespace");
    }

    /// Two files that each define `near`: `own` asserts in it, the other does not.
    fn near_files(own: &str) -> Ctx {
        let other = "fn near(a: f64) -> bool { a < 1.0 }\n#[test]\nfn u() {\n    assert!(near(f()));\n}\n";
        let files = [("crates/x/tests/it/own.rs".to_owned(), own.to_owned()), ("crates/x/tests/it/other.rs".to_owned(), other.to_owned())];
        Ctx { helpers: asserting_helpers(&files), ..Ctx::default() }
    }

    #[test]
    fn an_import_of_another_files_helper_is_not_a_call_with_a_path() {
        let own = "use super::other::near as comparison;\nfn near(a: f64) { assert!(a < 1.0); }\n#[test]\nfn t() {\n    near(f());\n}\n";
        assert_eq!(hits_in("crates/x/tests/it/own.rs", own, &near_files(own)), []);
        let called = own.replace("    near(f());", "    other::near(f());");
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &called, &near_files(&called)), [(4, "no-assertion")], "a call with a path");
        let raw = own.replace(" as comparison", " as r#near");
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &raw, &near_files(&raw)), [(4, "no-assertion")], "a raw alias that keeps the name");
        let imported = own.replace(" as comparison", "");
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &imported, &near_files(&imported)), [(4, "no-assertion")], "an import that keeps the name");
    }

    #[test]
    fn a_local_binding_shadows_a_called_helper() {
        let own = "fn near(a: f64) { assert!(a < 1.0); }\n#[test]\nfn t() {\n    let near = |_: f64| {};\n    near(f());\n}\n";
        assert_eq!(hits_in("crates/x/tests/it/own.rs", own, &near_files(own)), [(3, "no-assertion")]);
        let after = own.replace("    let near = |_: f64| {};\n    near(f());", "    near(f());\n    let near = |_: f64| {};\n    near(f());");
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &after, &near_files(&after)), [], "a call before the binding");
        let named = "fn check_result() { assert!(f()); }\n#[test]\nfn t() {\n    let check = check_result;\n    check();\n}\n";
        assert_eq!(hits_in("crates/x/tests/it/own.rs", named, &near_files(named)), [], "a name that says it checks");
    }

    /// A test that passes the asserting `body` to `keeping`, and its helpers.
    fn body_src() -> (&'static str, Ctx) {
        let src = "fn keeping(test: fn()) {\n    test();\n}\nfn body() {\n    assert_eq!(f(), 1);\n}\n#[test]\nfn t() {\n    keeping(body);\n}\n";
        (src, Ctx { helpers: asserting_helpers(&[("crates/x/src/tests.rs".to_owned(), src.to_owned())]), ..Ctx::default() })
    }

    #[test]
    fn a_helper_in_an_assertion_message_does_not_delegate() {
        let (src, ctx) = body_src();
        let message = src.replace("    keeping(body);", "    assert!(parse(input).is_ok(), \"{}\", keeping(body));");
        assert_eq!(hits_in("crates/x/src/tests.rs", &message, &ctx), [(8, "only-weak")], "the message runs only when the check fails");
        let condition = src.replace("    keeping(body);", "    assert!(parse(input).is_ok(), \"{}\", 1);\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &condition, &ctx), [], "a call of its own");
    }

    #[test]
    fn a_match_arm_binding_shadows_a_helper_in_its_guard() {
        let (src, ctx) = body_src();
        let guard = src.replace("    keeping(body);", "    match Some(noop as fn()) { Some(body) if run_body(body) => (), _ => () }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &guard, &ctx), [(8, "no-assertion")]);
        let after = guard.replace("_ => () }", "_ => () }\n    keeping(body);");
        assert_eq!(hits_in("crates/x/src/tests.rs", &after, &ctx), [], "the helper after the match");
        let label = src.replace("    keeping(body);", "    match row() { Row { body: _ } if run_body(body) => (), _ => () }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &label, &ctx), [], "a field label binds nothing");
        let next_arm = src.replace("    keeping(body);", "    match row() { Some(body) if ready() => {} _ if run_body(body) => (), _ => () }");
        assert_eq!(hits_in("crates/x/src/tests.rs", &next_arm, &ctx), [], "a guard after a block arm without a comma");
    }

    #[test]
    fn a_type_annotation_does_not_shadow_a_helper() {
        let (src, ctx) = body_src();
        let typed = format!("type body = fn();\n{}", src.replace("    keeping(body);", "    let cb: body = || {};\n    keeping(body);"));
        assert_eq!(hits_in("crates/x/src/tests.rs", &typed, &ctx), []);
        let bound = format!("type body = fn();\n{}", src.replace("    keeping(body);", "    let body: body = || {};\n    keeping(body);"));
        assert_eq!(hits_in("crates/x/src/tests.rs", &bound, &ctx), [(9, "no-assertion")], "a binding with the same name as its type");
        let closure = format!("type body = u8;\n{}", src.replace("    keeping(body);", "    let visit = |_: body| keeping(body);\n    visit(0);"));
        assert_eq!(hits_in("crates/x/src/tests.rs", &closure, &ctx), [], "a closure parameter's type binds nothing");
    }

    #[test]
    fn all_over_a_hexadecimal_literal_range_is_guarded() {
        let hex = "#[test]\nfn t() {\n    assert!((0x1u8..0x3u8).all(|x| x > 0));\n}\n";
        assert_eq!(hits(hex), []);
        assert_eq!(hits(&hex.replace("0x1u8..0x3u8", "0b11..0o3")), [(3, "all-unguarded")], "an empty range");
        assert_eq!(hits(&hex.replace("0x1u8..0x3u8", "0b1..0o3")), [], "binary and octal bounds");
    }

    #[test]
    fn a_pin_reads_the_same_literal_selector() {
        let pinned = "#[test]\nfn t() {\n    let got: Vec<u32> = r.items(\"active\").iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(\"active\").iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(pinned), []);
        let other = pinned.replace("items(\"active\").iter().all", "items(\"archived\").iter().all");
        assert_eq!(hits(&other), [(5, "all-unguarded")], "another selector");
        let chars =
            pinned.replace("items(\"active\").iter().map", "items('a').iter().map").replace("items(\"active\").iter().all", "items('b').iter().all");
        assert_eq!(hits(&chars), [(5, "all-unguarded")], "a character selector");
        let local = "#[test]\nfn t() {\n    let mut active = true;\n    let got: Vec<u32> = r.items(active).iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(active).iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(local), [], "an unchanged local selector");
        let changed = local.replace("    assert!(r.items(active)", "    active = false;\n    assert!(r.items(active)");
        assert_eq!(hits(&changed), [(7, "all-unguarded")], "a local selector changed after the snapshot");
        let accented = local.replace("active", "sélection");
        assert_eq!(hits(&accented), [], "an unchanged selector name with non-ASCII letters");
        let accented_changed = changed.replace("active", "sélection");
        assert_eq!(hits(&accented_changed), [(7, "all-unguarded")], "a selector name with non-ASCII letters changed after the snapshot");
        let passed = local.replace("    assert!(r.items(active)", "    toggle(&mut active);\n    assert!(r.items(active)");
        assert_eq!(hits(&passed), [(7, "all-unguarded")], "a local selector lent mutably after the snapshot");
        let field = local.replace("    assert!(r.items(active)", "    settings.active = false;\n    assert!(r.items(active)");
        assert_eq!(hits(&field), [], "a field of the same name");
        let range = local.replace("let mut active = true;", "let mut n = 3;").replace("items(active)", "items(0..n)");
        assert_eq!(hits(&range), [], "an unchanged range selector");
        let changed_range = range.replace("    assert!(r.items", "    n = 0;\n    assert!(r.items");
        assert_eq!(hits(&changed_range), [(7, "all-unguarded")], "a range selector changed after the snapshot");
    }

    #[test]
    fn a_parameter_named_like_a_table_is_not_the_table() {
        let src = "mod other {\n    const TABLE: [u8; 2] = [1, 2];\n}\nfn rows(TABLE: &[u8]) -> Vec<u8> {\n    TABLE.iter().copied().collect()\n}\n#[test]\nfn t() {\n    assert!(rows(&[]).iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), [(9, "all-unguarded")]);
    }

    #[test]
    fn a_pin_does_not_count_when_an_earlier_alias_shares_the_source() {
        let rc = "#[test]\nfn t() {\n    let r = Rc::new(RefCell::new(vec![1u8]));\n    let got: Vec<_> = r.borrow().iter().copied().collect();\n    assert_eq!(got, [1]);\n    assert!(r.borrow().iter().all(|n| *n > 0));\n}\n";
        assert_eq!(hits(rc), [], "an unchanged source");
        let aliased = rc
            .replace("    let got", "    let alias = Rc::clone(&r);\n    let got")
            .replace("    assert!(r.borrow()", "    alias.borrow_mut().clear();\n    assert!(r.borrow()");
        assert_eq!(hits(&aliased), [(8, "all-unguarded")], "an alias made before the snapshot");
        let populated = rc.replace("    let got", "    populate(&mut r);\n    let got");
        assert_eq!(hits(&populated), [], "a borrow that ends with its call");
        let counted = rc.replace("    let got", "    let _n = r.borrow().len();\n    let got");
        assert_eq!(hits(&counted), [], "a getter read before the snapshot");
        let borrowed = rc
            .replace("    let got", "    let alias = &r;\n    let got")
            .replace("    assert!(r.borrow()", "    alias.borrow_mut().clear();\n    assert!(r.borrow()");
        assert_eq!(hits(&borrowed), [(8, "all-unguarded")], "a borrow bound before the snapshot");
        let dropped = rc.replace("    let got", "    drop(Rc::clone(&r));\n    let got");
        assert_eq!(hits(&dropped), [], "a clone dropped before the snapshot");
        let scoped = rc.replace("    let got", "    {\n        let alias = Rc::clone(&r);\n        use_it(&alias);\n    }\n    let got");
        assert_eq!(hits(&scoped), [], "an alias whose block ends before the snapshot");
        let released = rc.replace("    let got", "    let alias = Rc::clone(&r);\n    drop(alias);\n    let got");
        assert_eq!(hits(&released), [], "an alias dropped before the snapshot");
        let discarded = rc.replace("    let got", "    let _ = Rc::clone(&r);\n    let got");
        assert_eq!(hits(&discarded), [], "a clone bound to `_`");
        let typed = "#[test]\nfn t() {\n    let got: Vec<[u8; \"x\".len()]> = r.items(\"active\").to_vec();\n    assert_eq!(got, vec![[1]]);\n    assert!(r.items(\"active\").iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(typed), [], "a literal in the snapshot's type");
    }

    #[test]
    fn a_field_label_in_a_pattern_does_not_shadow_a_helper() {
        let own = "fn near(a: f64) { assert!(a < 1.0); }\n#[test]\nfn t() {\n    let Row { near: _ } = row();\n    near(f());\n}\n";
        assert_eq!(hits_in("crates/x/tests/it/own.rs", own, &near_files(own)), []);
        let path = own.replace("Row { near: _ }", "model::near");
        let alone = Ctx { helpers: asserting_helpers(&[("crates/x/tests/it/own.rs".to_owned(), path.clone())]), ..Ctx::default() };
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &path, &alone), [], "a path segment binds nothing");
        let bound = own.replace("Row { near: _ }", "Row { near }");
        assert_eq!(hits_in("crates/x/tests/it/own.rs", &bound, &near_files(&bound)), [(3, "no-assertion")], "a field shorthand binds");
    }

    #[test]
    fn numeric_literals_are_one_token() {
        for s in ["1", "0x1F", "2.5f32", "1_000", "1e-3", "7usize"] {
            assert!(numeric_literal(s), "{s}");
        }
        for s in ["1+offset", "1..limit", "1usize-offset", "1<<4"] {
            assert!(!numeric_literal(s), "{s}");
        }
    }

    #[test]
    fn a_suffix_check_reads_source_only_when_the_checked_file_is_read() {
        let name = "#[test]\nfn t() {\n    assert!(generated_name().ends_with(\".rs\"));\n}\n";
        assert_eq!(only("reads-source", name), [], "a suffix check on a generated name");
        let names = "#[test]\nfn t() {\n    assert!(generated_names().iter().all(|name| name.ends_with(\".rs\")));\n}\n";
        assert_eq!(only("reads-source", names), [], "a suffix predicate over generated names");
        let other_read = "#[test]\nfn t() {\n    assert!(generated_name().ends_with(\".rs\"));\n}\n#[test]\nfn u() {\n    assert!(fs::read_to_string(\"data.json\").unwrap().contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", other_read), [], "another test reads a file the suffix check did not name");
        let same_name = "#[test]\nfn t() {\n    let p = generated_name();\n    assert!(p.ends_with(\".rs\"));\n}\n#[test]\nfn u() {\n    let p = data_path();\n    assert!(fs::read_to_string(p).unwrap().contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", same_name), [], "another test reads its own local of the same name");
        let read = "#[test]\nfn t() {\n    let p = newest();\n    assert!(p.ends_with(\".rs\"));\n    assert!(fs::read_to_string(p).unwrap().contains(\"x\"));\n}\n";
        assert_eq!(only("reads-source", read), [(4, "reads-source")], "the test reads the file");
        let src = "#[test]\nfn t() {\n    let path = newest();\n    if path.to_string_lossy().ends_with(\".rs\") {\n        assert!(fs::read_to_string(&path).unwrap().contains(\"x\"));\n    }\n}\n";
        assert_eq!(only("reads-source", src), [(4, "reads-source")], "the converted path is read");
        let src = "#[test]\nfn t() {\n    let path = newest();\n    assert!(path.to_string_lossy().ends_with(\".rs\"));\n}\n";
        assert_eq!(only("reads-source", src), [], "the converted path is not read");
        let src = "#[test]\nfn t() {\n    assert!(generated_name().to_string_lossy().ends_with(\".rs\"));\n}\n";
        assert_eq!(only("reads-source", src), [], "a conversion of a generated name");
        let src = "#[test]\nfn t() {\n    assert!(generated_name().to_string_lossy().ends_with(\".rs\"));\n    assert_eq!(fs::read_to_string(other_path()).unwrap(), \"x\");\n}\n";
        assert_eq!(only("reads-source", src), [(3, "reads-source")], "the same function reads a file, regardless of the receiver");
        let src = "#[test]\nfn t() {\n    let entry = newest();\n    if entry.path.to_string_lossy().ends_with(\".rs\") {\n        assert!(fs::read_to_string(&entry.path).unwrap().contains(\"x\"));\n    }\n}\n";
        assert_eq!(only("reads-source", src), [(4, "reads-source")], "the test reads the checked field");
        let src = "#[test]\nfn t() {\n    assert!(entry.path.to_string_lossy().ends_with(\".rs\"));\n    assert_eq!(load(&entry.path), \"x\");\n}\n#[cfg(test)]\nfn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", src), [(3, "reads-source")], "a separate helper reads the checked field");
        let src = "fn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        let p = newest();\n        assert!(p.ends_with(\".rs\"));\n        assert_eq!(load(&p), \"x\");\n    }\n}\n";
        assert_eq!(only("reads-source", src), [(9, "reads-source")], "a helper outside the test module reads the checked file");
        let found: Vec<_> = hits_in("crates/x/src/lib.rs", src, &ctx()).into_iter().filter(|h| h.1 == "reads-source").collect();
        assert_eq!(found, [(9, "reads-source")], "the reading helper is outside the test regions of a regular source file");
        let src = "#[test]\nfn t() {\n    let p = newest();\n    assert!(p.ends_with(\".rs\"));\n    assert_eq!(load::<String>(&p), \"x\");\n}\n#[cfg(test)]\nfn load<T>(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", src), [(4, "reads-source")], "a generic helper reads the checked file");
        let src = "#[test]\nfn t() {\n    let p = newest();\n    assert!(p.ends_with(\".rs\"));\n    assert_eq!(std::fs::read::<_>(&p).unwrap().len(), 1);\n}\n";
        assert_eq!(only("reads-source", src), [(4, "reads-source")], "a read with a turbofish");
        let src = "#[test]\nfn t() {\n    assert!(entry.path.to_string_lossy().ends_with(\".rs\"));\n    assert_eq!(load(&other.path), \"x\");\n}\n#[cfg(test)]\nfn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", src), [(3, "reads-source")], "the helper reads a file, regardless of its argument");
        let derived_helper = "#[test]\nfn t() {\n    let path = newest();\n    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();\n    assert!(name.ends_with(\".rs\"));\n    assert_eq!(load(&path), \"x\");\n}\n#[cfg(test)]\nfn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", derived_helper), [(5, "reads-source")], "the test calls a reading helper after checking a derived name");
        let other_call = "#[test]\nfn t() {\n    assert!(path.ends_with(\".rs\"));\n}\n#[test]\nfn u() {\n    assert_eq!(load(&path), \"x\");\n}\n#[cfg(test)]\nfn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", other_call), [], "only another test calls the reading helper");
        let declared = "#[test]\nfn t() {\n    fn read() -> u8 {\n        1\n    }\n    assert!(generated_name().ends_with(\".rs\"));\n}\n";
        assert_eq!(only("reads-source", declared), [], "a function named read is declared, not called");
        let helper = "#[cfg(test)]\nmod tests {\n    fn load(p: &Path) -> String {\n        if p.ends_with(\".rs\") {\n            return fs::read_to_string(p).unwrap();\n        }\n        String::new()\n    }\n    #[test]\n    fn t() {\n        assert_eq!(load(newest()), \"x\");\n    }\n}\n";
        assert_eq!(only("reads-source", helper), [(4, "reads-source")], "a helper in the test module reads the file");
        let split = "#[test]\nfn t() {\n    for p in listing() {\n        if !p.ends_with(\".rs\") {\n            continue;\n        }\n        assert_eq!(load(&p), \"x\");\n    }\n}\n#[cfg(test)]\nfn load(p: &Path) -> String {\n    fs::read_to_string(p).unwrap()\n}\n";
        assert_eq!(only("reads-source", split), [(4, "reads-source")], "a separate test helper reads the file");
        let walk = "#[test]\nfn t() {\n    for entry in std::fs::read_dir(&d).unwrap() {\n        let path = entry.unwrap().path();\n        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();\n        if !name.ends_with(\".rs\") {\n            continue;\n        }\n        assert!(check(&path));\n    }\n}\n";
        assert_eq!(only("reads-source", walk), [(6, "reads-source")], "a suffix check in a loop over a directory listing");
        let derived = "#[test]\nfn t() {\n    let path = newest();\n    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();\n    if name.ends_with(\".rs\") {\n        assert!(std::fs::read_to_string(&path).unwrap().contains(\"x\"));\n    }\n}\n";
        assert_eq!(only("reads-source", derived), [(5, "reads-source")], "the checked name comes from the path that is read");
        let generated =
            "#[test]\nfn t() {\n    for n in 0..3 {\n        let name = generated_name(n);\n        assert!(name.ends_with(\".rs\"));\n    }\n}\n";
        assert_eq!(only("reads-source", generated), [], "a loop over generated names lists no files");
        let nested = "#[test]\nfn t() {\n    let n = files.iter().filter(|p| p.to_str().is_some_and(|s| s.ends_with(\".rs\"))).count();\n    assert_eq!(n, 4);\n}\n";
        assert_eq!(only("reads-source", nested), [(3, "reads-source")], "a suffix check nested inside the closure of a listing filter");
    }

    #[test]
    fn suffix_selected_source_reads_include_streams() {
        for read in ["File::open(p)", "File :: open(p)", "reader.read_to_end(&mut bytes)", "reader.read_to_string(&mut text)", "fs::read(p)"] {
            let src = format!(
                "#[test]\nfn t() {{\n    let p = newest();\n    if p.ends_with(\".rs\") {{\n        let got = {read};\n        assert_eq!(check(got), 1);\n    }}\n}}\n"
            );
            assert_eq!(only("reads-source", &src), [(4, "reads-source")], "{read}");
            assert_eq!(only("reads-source", &src.replace(".rs", ".svg")), [], "{read}");
        }
        let name = "#[test]\nfn t() {\n    let p = newest();\n    assert_eq!(p.ends_with(\".rs\"), wanted());\n}\n";
        assert_eq!(only("reads-source", name), [], "the suffix check's result is compared, and nothing is read");
    }

    #[test]
    fn a_file_whose_last_route_was_removed_is_lost() {
        let child = "crates/x/src/a/child.rs";
        let paths = [child.to_owned()];
        let base = [("crates/x/src/lib.rs", "mod a;\n"), ("crates/x/src/a.rs", "mod child;\n")];
        let read_base = |p: &str| base.iter().find(|(f, _)| *f == p).map(|(_, s)| (*s).to_owned());
        for (lib, lost) in [("", true), ("mod a;\n", false), ("#[path = \"a/child.rs\"]\nmod again;\n", false)] {
            let head = [("crates/x/src/lib.rs", lib), ("crates/x/src/a.rs", "mod child;\n")];
            let read = |p: &str| head.iter().find(|(f, _)| *f == p).map(|(_, s)| (*s).to_owned());
            let found = lost_routes(&paths, &read, &path_overrides(head), &read_base, &Overrides::new());
            assert_eq!(found.contains_key(child), lost, "{lib:?}");
            if lost {
                assert!(found[child].iter().any(|p| p == "crates/x/src/lib.rs"), "the removed declaration's file is a base route");
            }
        }
        let common = "crates/x/tests/common/mod.rs".to_owned();
        let smoke = [("crates/x/tests/smoke.rs", "mod common;\n")];
        let read_smoke = |p: &str| smoke.iter().find(|(f, _)| *f == p).map(|(_, s)| (*s).to_owned());
        let smoke_routes = with_root_routes(path_overrides(smoke), &[smoke[0].0.to_owned(), common.clone()]);
        let deleted = lost_routes(
            std::slice::from_ref(&common),
            &|_| None,
            &with_root_routes(Overrides::new(), std::slice::from_ref(&common)),
            &read_smoke,
            &smoke_routes,
        );
        assert_eq!(deleted.get(&common).map(Vec::as_slice), Some(&[smoke[0].0.to_owned()][..]), "the deleted target root was its only route");
        let kept = lost_routes(std::slice::from_ref(&common), &read_smoke, &smoke_routes, &read_smoke, &smoke_routes);
        assert!(kept.is_empty(), "the target root still loads it");
        let never_loaded = [("crates/x/src/lib.rs", ""), ("crates/x/src/a.rs", "mod child;\n")];
        let read = |p: &str| never_loaded.iter().find(|(f, _)| *f == p).map(|(_, s)| (*s).to_owned());
        assert!(lost_routes(&paths, &read, &Overrides::new(), &read, &Overrides::new()).is_empty(), "a file no target loaded at the base either");
        let ctx = Ctx { module_cfgs: [(child.to_owned(), vec!["any()".to_owned()])].into_iter().collect(), ..ctx() };
        assert_eq!(hits_in(child, "#[test]\nfn t() {\n    assert_eq!(f(), 1);\n}\n", &ctx), [(2, "never-run")]);
    }

    #[test]
    fn deleting_only_comments_or_blank_lines_changes_no_test() {
        let path = "crates/x/src/tests.rs";
        let found = lint_file(path, "#[test]\nfn t() {}\n#[test]\nfn other() {}\n", &ctx());
        assert_eq!(found[0].test, "t");
        let diff = |deleted: &str| format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -3,2 +2,0 @@\n{deleted}");
        let changed = |deleted: &str| parse_diff(&diff(deleted), &|_, _| false);
        for deleted in ["-// a note after the test\n", "-\n-    // and a blank line\n"] {
            assert!(!touches(&found[0], changed(deleted)[path].as_ref()), "{deleted:?}");
        }
        for deleted in ["-    assert_eq!(f(), 1);\n", "-// test-lint: allow no-assertion checked by hand\n", "-/* x\n", "-// note\n-x();\n"] {
            assert!(touches(&found[0], changed(deleted)[path].as_ref()), "{deleted:?}");
        }
        let base = "#[test]\nfn t() {\n    let s = \"a\n// b\n\";\n    let r = r#\"\n\n\"#;\n}\n// after\n";
        assert_eq!(lines_in_literals(base), [4, 5, 7, 8].into_iter().collect());
        let in_base = |p: &str, line: usize| p == path && lines_in_literals(base).contains(&line);
        let in_string = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -4 +3,0 @@\n-// b\n");
        assert_eq!(parse_diff(&in_string, &in_base)[path], Some([3, 4].into_iter().collect()), "a line of a string literal");
        let after = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -10 +9,0 @@\n-// after\n");
        assert_eq!(parse_diff(&after, &in_base)[path], Some(BTreeSet::new()), "a comment outside every literal");
    }

    #[test]
    fn deleting_a_skip_comment_inside_a_test_exposes_the_return() {
        let path = "crates/x/src/tests.rs";
        let base = "#[test]\nfn t() {\n    if unavailable() {\n        // The fixture is optional.\n        return;\n    }\n    assert_eq!(f(), 1);\n}\n// after\n";
        let src = base.replace("        // The fixture is optional.\n", "");
        assert_eq!(only("early-return", base), []);
        assert_eq!(only("early-return", &src), [(4, "early-return")]);
        let lines = lines_affecting_tests(base);
        let can_change_test = |p: &str, line: usize| p == path && lines.contains(&line);
        let diff = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -4 +3,0 @@\n-        // The fixture is optional.\n");
        let changed = parse_diff(&diff, &can_change_test);
        assert_eq!(changed[path], Some([3, 4].into_iter().collect()));
        let found = lint_file(path, &src, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::EarlyReturn).unwrap();
        assert!(touches(hit, changed[path].as_ref()));
        let blank = base.replace("        // The fixture is optional.", "");
        let blank_lines = lines_affecting_tests(&blank);
        let diff = diff.replace("-        // The fixture is optional.", "-");
        assert_eq!(parse_diff(&diff, &|_, line| blank_lines.contains(&line))[path], Some([3, 4].into_iter().collect()));
        let after = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -9 +8,0 @@\n-// after\n");
        assert_eq!(parse_diff(&after, &can_change_test)[path], Some(BTreeSet::new()));
    }

    #[test]
    fn deleting_a_skip_comment_exposes_a_return_after_blank_lines() {
        let path = "crates/x/src/tests.rs";
        let base = "#[test]\nfn t() {\n    if unavailable() {\n        // The fixture is optional.\n\n\n        return;\n    }\n    assert_eq!(f(), 1);\n}\n";
        let src = base.replace("        // The fixture is optional.\n", "");
        assert_eq!(only("early-return", &src), [(6, "early-return")]);
        let lines = lines_affecting_tests(base);
        let can_change_test = |p: &str, line: usize| p == path && lines.contains(&line);
        let code_after = |p: &str, line: usize| if p == path { next_code_line(&src, line) } else { line };
        let diff = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -4 +3,0 @@\n-        // The fixture is optional.\n");
        let changed = parse_diff_in(&diff, &can_change_test, &code_after);
        let found = lint_file(path, &src, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::EarlyReturn).unwrap();
        assert!(touches(hit, changed[path].as_ref()), "{changed:?}");
        let spaced = base.replace("\n\n        return;", "\n        /* spacer */\n\n        return;");
        let src = spaced.replace("        // The fixture is optional.\n", "");
        let lines = lines_affecting_tests(&spaced);
        let can_change_test = |p: &str, line: usize| p == path && lines.contains(&line);
        let code_after = |p: &str, line: usize| if p == path { next_code_line(&src, line) } else { line };
        let changed = parse_diff_in(&diff, &can_change_test, &code_after);
        let found = lint_file(path, &src, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::EarlyReturn).unwrap();
        assert!(touches(hit, changed[path].as_ref()), "a block comment before the return: {changed:?}");
        let note = "#[test]\nfn t() {}\n// a note\n\n\nfn helper() {}\n";
        let after = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -3 +2,0 @@\n-// a note\n");
        let kept = note.replace("// a note\n", "");
        let code_after = |_: &str, line: usize| next_code_line(&kept, line);
        assert_eq!(parse_diff_in(&after, &|_, _| false, &code_after)[path], Some(BTreeSet::new()), "a comment outside every test");
        let replaced = base.replace("        // The fixture is optional.", "");
        let replacement = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -4 +4 @@\n-        // The fixture is optional.\n+\n");
        let code_after = |p: &str, line: usize| if p == path { next_code_line(&replaced, line) } else { line };
        let changed = parse_diff_in(&replacement, &can_change_test, &code_after);
        let found = lint_file(path, &replaced, &ctx());
        let hit = found.iter().find(|h| h.rule == Rule::EarlyReturn).unwrap();
        assert!(touches(hit, changed[path].as_ref()), "a skip comment replaced by a blank line: {changed:?}");
        let import = "fn helper() {}\nuse x::y;\n\n\n#[test]\nfn t() {}\n";
        let kept = import.replace("use x::y;\n", "");
        let removed = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -2 +1,0 @@\n-use x::y;\n");
        let code_after = |_: &str, line: usize| next_code_line(&kept, line);
        let changed = parse_diff_in(&removed, &|_, _| true, &code_after);
        let found = lint_file(path, &kept, &ctx());
        assert_eq!(found[0].rule, Rule::NoAssertion);
        assert!(!touches(&found[0], changed[path].as_ref()), "an import deleted before blank lines: {changed:?}");
    }

    #[test]
    fn a_grouped_run_block_writes_to_the_environment_file() {
        let block = "run: |\n  {\n    echo \"MY_SAMPLES=fixtures\"\n  } >> \"$GITHUB_ENV\"\n";
        assert_eq!(upper_words(block).collect::<Vec<_>>(), ["MY_SAMPLES"]);
        let printed = "run: |\n  echo \"MY_SAMPLES=fixtures\"\n  echo OTHER=1 >> \"$GITHUB_ENV\"\n";
        assert!(!upper_words(printed).any(|n| n == "MY_SAMPLES"));
    }

    #[test]
    fn a_folded_run_block_is_one_command_line() {
        let folded = "- run: >-\n    echo\n    MY_SAMPLES=fixtures\n";
        assert!(!upper_words(folded).any(|n| n == "MY_SAMPLES"), "an echo argument after folding");
        let separate = "- run: >-\n    echo hi\n\n    MY_SAMPLES=fixtures cargo test\n";
        assert_eq!(upper_words(separate).collect::<Vec<_>>(), ["MY_SAMPLES"], "a blank line keeps the break");
        let deeper = "- run: >\n    echo hi\n      MY_SAMPLES=fixtures cargo test\n";
        assert_eq!(upper_words(deeper).collect::<Vec<_>>(), ["MY_SAMPLES"], "a deeper line keeps its break");
        assert_eq!(fold_block(&["  a", "  b", "", "  c", "    d", "  e"], None), "a b\nc\n  d\ne\n");
        let explicit = "- run: >2-\n      echo hi\n    MY_SAMPLES=fixtures cargo test\n";
        assert_eq!(upper_words(explicit).collect::<Vec<_>>(), ["MY_SAMPLES"], "an indentation indicator sets the indentation");
    }

    #[test]
    fn an_assignment_follows_a_separator_without_a_space() {
        assert_eq!(upper_words("run: true&&MY_SAMPLES=fixtures cargo test\n").collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert!(!upper_words("run: echo \"a&&MY_SAMPLES=fixtures\"\n").any(|n| n == "MY_SAMPLES"), "inside quotes");
    }

    #[test]
    fn only_a_stdout_redirection_writes_to_the_environment_file() {
        assert!(!writes_env_file("echo \"MY_SAMPLES=fixtures\" 2>> \"$GITHUB_ENV\""));
        assert!(writes_env_file("echo \"MY_SAMPLES=fixtures\" 1>> \"$GITHUB_ENV\""));
        assert!(writes_env_file("echo \"MY_SAMPLES=fixtures\" &>> \"$GITHUB_ENV\""));
        let group = "run: { echo \"MY_SAMPLES=fixtures\" >> \"$GITHUB_ENV\"; echo done > setup.log; }\n";
        assert_eq!(upper_words(group).collect::<Vec<_>>(), ["MY_SAMPLES"], "a redirection of the next command");
        assert!(writes_env_file("echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\" && echo done > setup.log"));
        assert!(!writes_env_file("echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\" > a.log; echo done"), "the same command");
    }

    #[test]
    fn a_literal_run_block_ends_at_the_next_step_key() {
        let step = "- run: |\n    cargo test\n  env:\n    MY_SAMPLES: fixtures\n";
        assert_eq!(upper_words(step).collect::<Vec<_>>(), ["MY_SAMPLES"]);
        let nested = "- run: |\n    cargo test\n    MY_SAMPLES: fixtures\n";
        assert!(!upper_words(nested).any(|n| n == "MY_SAMPLES"), "a line of the script");
    }

    #[test]
    fn a_later_stdout_redirection_replaces_the_environment_file() {
        assert!(writes_env_file("echo \"MY_SAMPLES=fixtures\" >> \"$GITHUB_ENV\""));
        assert!(!writes_env_file("echo \"MY_SAMPLES=fixtures\" >> \"$GITHUB_ENV\" > setup.log"));
        assert!(!writes_env_file("echo MY_SAMPLES=fixtures >> ${GITHUB_ENV} >&2"));
        assert!(writes_env_file("echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\" 2> err.log"));
        assert!(writes_env_file("echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\" 2>&1"));
        assert!(writes_env_file("echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\" | cat > out.log"));
        assert!(writes_env_file("{ echo MY_SAMPLES=fixtures >> \"$GITHUB_ENV\"; } > out.log"));
        let block = "run: echo \"MY_SAMPLES=fixtures\" >> \"$GITHUB_ENV\" > setup.log\n";
        assert!(!upper_words(block).any(|n| n == "MY_SAMPLES"));
    }

    #[test]
    fn an_unquoted_search_pattern_sets_no_variable() {
        assert!(!upper_words("run: grep MY_SAMPLES=fixtures settings.txt").any(|n| n == "MY_SAMPLES"));
        assert!(upper_words("run: A=1 MY_SAMPLES=fixtures cargo test").any(|n| n == "MY_SAMPLES"));
    }

    #[test]
    fn the_print_exemption_reads_the_command_name() {
        assert!(upper_words("run: export NOTE='echo' \"MY_SAMPLES=fixtures\"; cargo test").any(|n| n == "MY_SAMPLES"));
        assert!(upper_words("run: export NOTE=echo MY_SAMPLES=fixtures; cargo test").any(|n| n == "MY_SAMPLES"));
    }

    #[test]
    fn printing_the_environment_file_path_writes_nothing_to_it() {
        for line in
            ["  echo \"MY_SAMPLES=fixtures\" \"$GITHUB_ENV\"", "  echo MY_SAMPLES=fixtures $GITHUB_ENV", "  echo \"MY_SAMPLES=x\" ${GITHUB_ENV}"]
        {
            assert!(!upper_words(line).any(|n| n == "MY_SAMPLES"), "{line}");
        }
    }

    #[test]
    fn a_discarded_tuple_runs_its_elements() {
        let src = "#[test]\nfn t() {\n    let _ = (|| (), { assert_eq!(f(), 1); });\n}\n";
        assert_eq!(only("no-assertion", src), []);
    }

    #[test]
    fn a_change_between_a_size_read_and_all_in_one_assertion_voids_the_guard() {
        let mutated =
            "#[test]\nfn t() {\n    let mut xs = f();\n    assert!({ let ok = xs.iter().all(|x| valid(x)); xs.push(1); ok } && xs.len() == 1);\n}\n";
        assert_eq!(only("all-unguarded", mutated), [(4, "all-unguarded")]);
    }

    #[test]
    fn a_length_guard_covers_only_its_own_collection() {
        let other = "#[test]\nfn t() {\n    let xs = f();\n    let ys = g();\n    assert_eq!(xs.len(), 2);\n    assert!(ys.windows(2).all(|w| w[0] < w[1]));\n}\n";
        assert_eq!(only("all-unguarded", other), [(6, "all-unguarded")]);
        assert_eq!(only("all-unguarded", &other.replace("ys.windows", "xs.windows")), []);
    }

    #[test]
    fn a_size_check_joined_by_or_guards_no_all() {
        let joined = "#[test]\nfn t() {\n    let xs = f();\n    assert!(xs.len() >= 2 || xs.windows(2).all(|w| w[0] < w[1]));\n}\n";
        assert_eq!(only("all-unguarded", joined), [(4, "all-unguarded")]);
        assert_eq!(only("all-unguarded", &joined.replace("||", "&&")), []);
    }

    #[test]
    fn an_index_guards_only_the_collection_it_reads() {
        let other = "#[test]\nfn t() {\n    let expected = f();\n    let actual = g();\n    let _ = expected[1];\n    assert!(actual.iter().all(|x| valid(x)));\n}\n";
        assert_eq!(only("all-unguarded", other), [(6, "all-unguarded")]);
        assert_eq!(only("all-unguarded", &other.replace("expected[1]", "actual[1]")), []);
    }

    #[test]
    fn an_index_does_not_guard_full_chunks_of_its_item() {
        let chunks = "#[test]\nfn t() {\n    assert!(rows()[1].as_chunks::<2>().0.iter().all(|[a, b]| a == b));\n}\n";
        assert_eq!(only("all-unguarded", chunks), [(3, "all-unguarded")]);
    }

    #[test]
    fn a_selector_name_may_have_no_ascii_letters() {
        let local = "#[test]\nfn t() {\n    let mut active = true;\n    let got: Vec<u32> = r.items(active).iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(active).iter().all(|j| j.ok));\n}\n";
        let changed = local.replace("    assert!(r.items(active)", "    active = false;\n    assert!(r.items(active)");
        assert_eq!(hits(&changed.replace("active", "选")), [(7, "all-unguarded")], "a selector changed after the snapshot");
        assert_eq!(hits(&local.replace("active", "选")), [], "an unchanged selector");
    }

    #[test]
    fn an_indexed_local_may_have_no_ascii_letters() {
        let indexed = "#[test]\nfn t() {\n    let 数 = [Input { n: 5 }];\n    assert_eq!(数[0].len(), 5);\n}\n";
        assert_eq!(only("fixture-only", indexed), []);
        let whole = indexed.replace("数[0].len()", "数.len()");
        assert_eq!(only("fixture-only", &whole), only("fixture-only", &whole.replace('数', "xs")));
    }

    #[test]
    fn assignment_text_inside_a_quoted_value_sets_no_variable() {
        for line in ["  message=\"MY_SAMPLES=fixtures\"", "  echo \"A=1 MY_SAMPLES=2\" >> \"$GITHUB_ENV\""] {
            assert!(!upper_words(line).any(|n| n == "MY_SAMPLES"), "{line}");
        }
        assert_eq!(upper_words("  message=\"x\" MY_SAMPLES=y cargo test").collect::<Vec<_>>(), ["MY_SAMPLES"]);
    }

    #[test]
    fn a_path_call_of_the_same_name_does_not_call_the_closure() {
        let loop_of = |body: &str| format!("#[test]\nfn t() {{\n    let mut app = app();\n    for c in COMMANDS {{\n        {body}\n    }}\n}}\n");
        let census = |body: &str| hits(&loop_of(body)).into_iter().filter(|h| h.1 == "census").collect::<Vec<_>>();
        assert_eq!(census("let run = || app.run(c); other::run(); assert!(menu(c).is_some());"), [(2, "census")]);
        assert_eq!(census("let run = || app.run(c); run(); assert!(menu(c).is_some());"), []);
    }

    #[test]
    fn pattern_bindings_shadow_calls_of_a_stored_closure() {
        let source = |body: &str| format!("let run = || app.run(c); {body}");
        for body in ["for run in [|| ()] { run(); }", "consume(|run| { run(); });", "match value { Some(run) => { run(); } _ => {} }"] {
            let code = mask(&source(body));
            assert_eq!(closure_calls(&code, "run", 0, 23, code.len(), false), Vec::<usize>::new(), "{body}");
        }
        for body in ["for run in [|| ()] { run(); } run();", "for other in [|| ()] { run(); }"] {
            let code = mask(&source(body));
            let calls = closure_calls(&code, "run", 0, 23, code.len(), false);
            assert_eq!(calls.len(), 1, "{body}");
            assert_eq!(&code[calls[0]..calls[0] + 5], b"run()", "{body}");
        }
        let src = "#[test]\nfn t() {\n    let mut app = app();\n    for c in COMMANDS {\n        let run = || app.run(c);\n        for run in [|| ()] { run(); }\n        assert!(menu(c).is_some());\n    }\n}\n";
        assert_eq!(only("census", src), [(2, "census")]);
    }

    #[test]
    fn struct_field_labels_preserve_outer_closure_calls_and_initializers() {
        for body in [
            "for Row { run: other } in rows { run(); }",
            "consume(|Row { run: other }| { run(); });",
            "match value { Row { run: other } => { run(); } }",
        ] {
            let code = mask(&format!("let run = || app.run(c); {body}"));
            let calls = closure_calls(&code, "run", 0, 23, code.len(), false);
            assert_eq!(calls.len(), 1, "{body}");
            assert_eq!(&code[calls[0]..calls[0] + 5], b"run()", "{body}");
            assert!(reaching_init(&code, "run", calls[0]).flatten().is_some(), "{body}");
        }
        for body in [
            "for Row { run } in rows { run(); }",
            "for Row { x: run } in rows { run(); }",
            "consume(|Row { run }| { run(); });",
            "consume(|Row { x: run }| { run(); });",
            "match value { Row { run } => { run(); } }",
            "match value { Row { x: run } => { run(); } }",
        ] {
            let code = mask(&format!("let run = || app.run(c); {body}"));
            assert_eq!(closure_calls(&code, "run", 0, 23, code.len(), false), Vec::<usize>::new(), "{body}");
            let at = code.windows(5).rposition(|word| word == b"run()").unwrap();
            assert_eq!(reaching_init(&code, "run", at), Some(None), "{body}");
        }
    }

    #[test]
    fn a_conditional_equality_does_not_guard_all() {
        let src = "#[test]\nfn t() {\n    assert_eq!(xs, [1]);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        let conditional = src.replace("    assert_eq!(xs, [1]);", "    if check_first { assert_eq!(xs, [1]); }");
        assert_eq!(only("all-unguarded", &conditional), [(4, "all-unguarded")]);
        let same_branch =
            "#[test]\nfn t() {\n    if check_first {\n        assert_eq!(xs, [1]);\n        assert!(xs.iter().all(|x| *x > 0));\n    }\n}\n";
        assert_eq!(hits(same_branch), [], "the equality runs whenever the assertion in its branch does");
    }

    #[test]
    fn a_count_stops_guarding_when_a_mutable_reference_is_passed_on() {
        let src =
            "#[test]\nfn t() {\n    let xs = &mut f();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        let taken = src.replace("    assert!(xs", "    std::mem::take(xs);\n    assert!(xs");
        assert_eq!(hits(&taken), [(7, "all-unguarded")]);
        let printed = src.replace("    assert!(xs", "    println!(\"{:?}\", xs);\n    assert!(xs");
        assert_eq!(hits(&printed), [], "a macro only reads it");
    }

    #[test]
    fn a_grouped_read_preserves_a_mutable_references_count_guard() {
        let src =
            "#[test]\nfn t() {\n    let xs = &mut f();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        for read in ["(xs).len();", "(a, xs);", "println!(\"{:?}\", xs);"] {
            let grouped = src.replace("    assert!(xs", &format!("    {read}\n    assert!(xs"));
            assert_eq!(only("all-unguarded", &grouped), [], "{read}");
        }
        for call in
            ["std::mem::take(xs);", "consume(a, xs);", "consumer.consume(xs);", "(consumer)(xs);", "std::mem::take((xs));", "consume(a, ((xs)));"]
        {
            let passed = src.replace("    assert!(xs", &format!("    {call}\n    assert!(xs"));
            assert_eq!(only("all-unguarded", &passed), [(7, "all-unguarded")], "{call}");
        }
    }

    #[test]
    fn assigning_a_grouped_collection_invalidates_its_count_guard() {
        let src =
            "#[test]\nfn t() {\n    let mut xs = f();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(only("all-unguarded", src), []);
        for change in ["(xs) = vec![];", "((xs)) = vec![];", "(xs, _) = (vec![], 0);", "[_, (xs, _)] = [x, (vec![], 0)];"] {
            let changed = src.replace("    assert!(xs", &format!("    {change}\n    assert!(xs"));
            assert_eq!(only("all-unguarded", &changed), [(7, "all-unguarded")], "{change}");
        }
        for read in ["(xs).len();", "let pair = (&xs, 0);", "assert_eq!((&xs, 0), (&ys, 0));"] {
            let read = src.replace("    assert!(xs", &format!("    {read}\n    assert!(xs"));
            assert_eq!(only("all-unguarded", &read), [], "{read}");
        }
    }

    #[test]
    fn calls_in_a_nested_fn_body_do_not_poll() {
        for item in [
            "fn unused() {\n            probe();\n        }",
            "fn unused<F: Fn(u8)>(f: F) -> u8 {\n            probe()\n        }",
            "fn unused() -> [u8; 1] {\n            [probe()]\n        }",
            "fn vérifier() {\n            probe();\n        }",
        ] {
            let src = format!(
                "fn wait() {{\n    let t0 = Instant::now();\n    while t0.elapsed() < D {{\n        {item}\n        thread::sleep(D);\n    }}\n}}\n"
            );
            assert_eq!(hits(&src).iter().filter(|h| h.1 == "sleep").count(), 1, "{src}");
        }
        let direct =
            "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed() < D {\n        probe();\n        thread::sleep(D);\n    }\n}\n";
        assert_eq!(hits(direct).iter().filter(|h| h.1 == "sleep").count(), 0);
        let called = direct.replace("probe();", "fn vérifier() { probe(); }\n        vérifier();");
        assert_eq!(hits(&called).iter().filter(|h| h.1 == "sleep").count(), 0, "a call to a non-ASCII nested fn polls");
    }

    #[test]
    fn conversions_of_types_the_test_names_are_not_fixture_reads() {
        for src in [
            "#[test]\nfn t() {\n    let result = Input { n: 5 }.to_string();\n    assert_eq!(result, \"5\");\n}\n",
            "#[test]\nfn t() {\n    let input = Input { n: 5 };\n    let shown = input.to_string();\n    assert_eq!(shown, \"5\");\n}\n",
            "#[test]\nfn t() {\n    let shown = Kind::A.to_string();\n    assert_eq!(shown, \"a\");\n}\n",
            "#[test]\nfn t() {\n    let c: u8 = 5.into();\n    assert_eq!(c, 5);\n}\n",
            "#[test]\nfn t() {\n    let pair = Pair(5, Kind::A);\n    assert_eq!(pair.1.to_string(), \"a\");\n}\n",
            "#[test]\nfn t() {\n    let pair = (Input { n: 5 },);\n    assert_eq!(pair.0.clone().n, 6);\n}\n",
            "#[test]\nfn t() {\n    let pair = (5, Kind::A);\n    assert_eq!(pair.1.to_string(), \"a\");\n}\n",
            "#[test]\nfn t() {\n    let xs = [Input { n: 5 }];\n    assert_eq!(xs[0].len(), 5);\n}\n",
            "#[test]\nfn t() {\n    let xs = [[Input { n: 5 }]];\n    assert_eq!(xs[0][0].len(), 5);\n}\n",
        ] {
            assert_eq!(only("fixture-only", src), [], "{src}");
        }
        for src in [
            "#[test]\nfn t() {\n    let name = \"x\".to_string();\n    assert_eq!(name, \"x\");\n}\n",
            "#[test]\nfn t() {\n    let xs = vec![Input { n: 5 }];\n    assert_eq!(xs.len(), 1);\n}\n",
            "#[test]\nfn t() {\n    let xs = [[1, 2]];\n    assert_eq!(xs[0].len(), 2);\n}\n",
            "#[test]\nfn t() {\n    let input = Input { n: 5 };\n    assert_eq!(input.n.to_string(), \"5\");\n}\n",
            "#[test]\nfn t() {\n    let pair = Pair(5, Kind::A);\n    assert_eq!(pair.0.to_string(), \"5\");\n}\n",
            "#[test]\nfn t() {\n    let pair = (5, Kind::A);\n    assert_eq!(pair.0.to_string(), \"5\");\n}\n",
            "#[test]\nfn t() {\n    let pair = (Pair(5));\n    assert_eq!(pair.0.to_string(), \"5\");\n}\n",
        ] {
            assert_eq!(only("fixture-only", src), [(2, "fixture-only")], "{src}");
        }
    }

    #[test]
    fn operators_on_user_values_are_not_fixture_reads() {
        for expr in [
            "Amount(2) + Amount(3)",
            "2 * Amount(3)",
            "Amount(3) % 2",
            "Amount(2) << 1",
            "1 >> Amount(2)",
            "Amount(2) & Amount(3)",
            "Amount(2) | Amount(3)",
            "Amount(2) ^ Amount(3)",
            "-Amount(2)",
            "!Amount(2)",
            "Some(Amount(2) + Amount(3))",
            "2 + vec![Amount(3)]",
        ] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, Amount(5));\n}}\n");
            assert_eq!(only("constant-echo", &src), [], "{expr}");
        }
        for expr in ["a + a", "a - a", "a / 2", "-a", "!a", "row.0 + a", "(a) + a", "&a + &a"] {
            let src = format!("#[test]\nfn t() {{\n    let a = Amount(2);\n    let row = Row(a);\n    assert_eq!({expr}, Amount(4));\n}}\n");
            assert_eq!(only("fixture-only", &src), [], "{expr}");
        }
        let computed = "#[test]\nfn t() {\n    let a = Amount(2);\n    let actual = a + a;\n    assert_eq!(actual, Amount(4));\n}\n";
        assert_eq!(only("fixture-only", computed), []);
        let indexed = "#[test]\nfn t() {\n    let xs = [Amount(2), Amount(3)];\n    assert_eq!(xs[0] + xs[1], Amount(5));\n}\n";
        assert_eq!(only("fixture-only", indexed), [], "an indexed element of a user-value array");
        let primitive = indexed.replace("Amount(2), Amount(3)", "2, 3");
        assert_eq!(only("fixture-only", &primitive), [(2, "fixture-only")], "an indexed element of a primitive array");
        let nested = "#[test]\nfn t() {\n    let rows = [[Amount(2), Amount(3)]];\n    assert_eq!(rows[0][0] + rows[0][1], Amount(5));\n}\n";
        assert_eq!(only("fixture-only", nested), [], "an element indexed twice out of a user-value array");
        let nested_primitive = nested.replace("Amount(2), Amount(3)", "2, 3");
        assert_eq!(only("fixture-only", &nested_primitive), [(2, "fixture-only")], "an element indexed twice out of a primitive array");
    }

    #[test]
    fn casts_and_turbofish_types_are_not_operators_on_user_values() {
        for expr in ["Kind::A as u8 + 1", "(Kind::A as u8) << 2", "None::<Vec<Amount>>"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, EXPECTED);\n}}\n");
            assert_eq!(only("constant-echo", &src), [(2, "constant-echo")], "{expr}");
        }
        for expr in ["Kind::A + 1", "Some::<Amount>(Amount(2)) >> 1"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, EXPECTED);\n}}\n");
            assert_eq!(only("constant-echo", &src), [], "{expr} runs an operator on a user value");
        }
        let cast_local = "#[test]\nfn t() {\n    let k = Kind::A as u8;\n    assert_eq!(k + 1, 2);\n}\n";
        assert_eq!(only("fixture-only", cast_local), [(2, "fixture-only")]);
        for computed in [
            "#[test]\nfn t() {\n    let got = compute();\n    assert_eq!(got as u8, 2);\n}\n",
            "#[test]\nfn t() {\n    let got = compute() as u8;\n    assert_eq!(got, 2);\n}\n",
        ] {
            assert_eq!(only("constant-echo", computed), [], "{computed}");
            assert_eq!(only("fixture-only", computed), [], "{computed}");
        }
    }

    #[test]
    fn literal_operators_and_user_value_borrows_remain_inert() {
        for expr in ["2 + 3", "MAX * 2", "!2", "-2", "Amount(2) == Amount(3)", "&Amount(2)", "Amount(2)..Amount(3)", "(Amount(2), 2 + 3)"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, EXPECTED);\n}}\n");
            assert_eq!(only("constant-echo", &src), [(2, "constant-echo")], "{expr}");
        }
        for expr in ["&a", "a == a", "a != a", "a < a", "a >= a", "a..a", "row.0 + 2", "xs.len() + 2"] {
            let src = format!(
                "#[test]\nfn t() {{\n    let a = Amount(2);\n    let row = Row(2);\n    let xs = vec![a];\n    assert_eq!({expr}, EXPECTED);\n}}\n"
            );
            assert_eq!(only("fixture-only", &src), [(2, "fixture-only")], "{expr}");
        }
    }

    #[test]
    fn container_conversions_can_test_element_implementations() {
        for (init, field) in
            [("vec![Input { n: 5 }]", "[0].n"), ("vec![Some(Input { n: 5 })]", "[0].as_ref().unwrap().n"), ("vec![vec![Input { n: 5 }]]", "[0][0].n")]
        {
            let src = format!("#[test]\nfn t() {{\n    let xs = {init};\n    let cloned = xs.clone();\n    assert_eq!(cloned{field}, 6);\n}}\n");
            assert_eq!(only("fixture-only", &src), [], "{init}");
        }
        let alias = "#[test]\nfn t() {\n    let input = Input { n: 5 };\n    let xs = vec![input; 2];\n    let alias = xs;\n    assert_eq!(alias.to_vec()[0].n, 6);\n}\n";
        assert_eq!(only("fixture-only", alias), []);
        let view = alias.replace("alias.to_vec()", "alias.as_slice().to_vec()");
        assert_eq!(only("fixture-only", &view), []);
        let non_ascii = "#[test]\nfn t() {\n    let 数 = vec![Input { n: 5 }];\n    assert_eq!(数.clone()[0].n, 6);\n}\n";
        assert_eq!(only("fixture-only", non_ascii), [], "a non-ASCII container local");
        let primitive = "#[test]\nfn t() {\n    let 数 = vec![5];\n    assert_eq!(数.clone()[0], 6);\n}\n";
        assert_eq!(only("fixture-only", primitive), [(2, "fixture-only")], "a non-ASCII local of primitive values");
        let element = "#[test]\nfn t() {\n    let 数 = [Input { n: 5 }];\n    assert_eq!(数[0].clone().n, 6);\n}\n";
        assert_eq!(only("fixture-only", element), [], "a clone of an element of a non-ASCII local");
        let primitive_element = "#[test]\nfn t() {\n    let 数 = [5];\n    assert_eq!(数[0].clone(), 6);\n}\n";
        assert_eq!(only("fixture-only", primitive_element), [(2, "fixture-only")], "a clone of a primitive element");
        for expr in ["vec![Input { n: 5 }].len()", "vec![5].clone().len()"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, 1);\n}}\n");
            assert_eq!(only("constant-echo", &src), [(2, "constant-echo")], "{expr}");
        }
    }

    #[test]
    fn conversions_of_container_method_results_do_not_inspect_elements() {
        let local = |name: &str, _: usize| match name {
            "xs" => Some((false, "vec![Input{n:5}]".to_owned(), 0)),
            "row" => Some((true, "Row{items:vec![Input{n:5}]}".to_owned(), 0)),
            _ => None,
        };
        for receiver in [
            "vec![Input{n:5}].len()",
            "[Input{n:5}].is_empty()",
            "(Input{n:5},).type_id()",
            "Some(Input{n:5}).is_some()",
            "xs.len()",
            "row.items.is_empty()",
            "vec![Input{n:5}].as_slice().len()",
        ] {
            assert!(!holds_user_value(receiver, 0, &local), "{receiver}");
        }
        for expr in ["vec![Input { n: 5 }].len().to_string()", "vec![Input { n: 5 }].is_empty().to_string()"] {
            let src = format!("#[test]\nfn t() {{\n    assert_eq!({expr}, \"1\");\n}}\n");
            assert_eq!(only("constant-echo", &src), [(2, "constant-echo")], "{expr}");
        }
        for receiver in [
            "vec![Input{n:5}]",
            "[Input{n:5}]",
            "(Input{n:5},)",
            "Some(Input{n:5})",
            "xs",
            "row.items",
            "vec![Input{n:5}].as_slice().as_ref().clone().to_vec().to_owned()",
        ] {
            assert!(holds_user_value(receiver, 0, &local), "{receiver}");
        }
    }

    #[test]
    fn qualified_user_types_and_their_fields_keep_their_value_kind() {
        for init in ["Input { n: 5 }", "model::Input { n: 5 }", "outer::model::Input { n: 5 }", "model::Input(5)"] {
            let src = format!("#[test]\nfn t() {{\n    let input = {init};\n    assert_eq!(input.to_string(), \"5\");\n}}\n");
            assert_eq!(only("fixture-only", &src), [], "{init}");
        }
        for (init, field) in [("model::Input { n: 5 }", "n"), ("model::Input(5)", "0")] {
            let src = format!("#[test]\nfn t() {{\n    let input = {init};\n    assert_eq!(input.{field}.to_string(), \"5\");\n}}\n");
            assert_eq!(only("fixture-only", &src), [(2, "fixture-only")], "{init}");
            let user = src.replacen('5', "model::Kind::A", 1);
            assert_eq!(only("fixture-only", &user), [], "{init}");
        }
    }

    #[test]
    fn field_initializers_resolve_names_before_their_binding() {
        let src = "#[test]\nfn t() {\n    let input = Input { n: 5 };\n    let input = Input { n: input.n };\n    assert_eq!(input.n.to_string(), \"5\");\n}\n";
        assert_eq!(only("fixture-only", src), [(2, "fixture-only")]);
        let user_field = src.replace("n: 5", "n: Kind::A");
        assert_eq!(only("fixture-only", &user_field), [], "the earlier field holds a user type");
        let aliased = src.replace(
            "    assert_eq!(input.n",
            "    let alias = input;\n    let alias = alias;\n    let input = Input { n: Kind::A };\n    assert_eq!(alias.n",
        );
        assert_eq!(only("fixture-only", &aliased), [(2, "fixture-only")], "the alias resolves before the later binding");
        let user_alias = user_field.replace(
            "    assert_eq!(input.n",
            "    let alias = input;\n    let alias = alias;\n    let input = Input { n: 5 };\n    assert_eq!(alias.n",
        );
        assert_eq!(only("fixture-only", &user_alias), [], "the aliased field holds a user type");
    }

    #[test]
    fn only_a_setter_or_an_environment_file_write_makes_a_quoted_assignment() {
        for line in
            ["run: cargo test -- \"MY_SAMPLES=fixtures\"", "  cargo run 'MY_SAMPLES=fixtures'", "run: cargo test -- env \"MY_SAMPLES=fixtures\""]
        {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), Vec::<String>::new(), "{line}");
        }
        for line in ["run: export \"MY_SAMPLES=fixtures\"", "run: /usr/bin/env \"MY_SAMPLES=fixtures\" cargo test"] {
            assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"], "{line}");
        }
    }

    #[test]
    fn a_pipe_of_both_streams_is_one_pipe() {
        let line = "  echo \"MY_SAMPLES=fixtures\" |& tee -a \"$GITHUB_ENV\"";
        assert_eq!(upper_words(line).collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert_eq!(upper_words("  echo \"MY_SAMPLES=fixtures\" & tee -a \"$GITHUB_ENV\"").collect::<Vec<_>>(), Vec::<String>::new());
        let quoted_pipe = "  echo \"MY_SAMPLES=fixtures\" |& tee 'backup|copy' \"$GITHUB_ENV\"";
        assert_eq!(upper_words(quoted_pipe).collect::<Vec<_>>(), ["MY_SAMPLES"], "a pipe inside a quoted file name");
    }

    #[test]
    fn a_hash_after_an_escaped_space_stays_in_its_word() {
        assert_eq!(upper_words("run: \"echo a\\\\ #b; export MY_SAMPLES=x\"").collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert_eq!(upper_words("run: \"echo a #b; export MY_SAMPLES=x\"").collect::<Vec<_>>(), Vec::<String>::new());
        let continued = "run: \"true; \\\\\\n# note; export MY_SAMPLES=x\"";
        assert_eq!(upper_words(continued).collect::<Vec<_>>(), Vec::<String>::new(), "a comment after a line continuation");
    }

    #[test]
    fn a_return_type_arrow_does_not_close_generic_arguments() {
        let m = b"actual, f::<fn() -> u8, u16>()";
        assert_eq!(split_args(m, 0, m.len()), [(0, 6), (7, m.len())]);
    }

    #[test]
    fn an_uncalled_closure_with_a_non_ascii_name_runs_no_assertion() {
        let src = "#[test]\nfn t() {\n    let _vérifier = || assert_eq!(compute(), 1);\n}\n";
        assert_eq!(hits(src), [(2, "no-assertion")]);
        assert_eq!(hits(&src.replace(";\n}", ";\n    _vérifier();\n}")), [], "a called closure");
        let long_comment = src.replace("let _vérifier", &format!("let /* {} */ _vérifier", "x".repeat(1100)));
        assert_eq!(hits(&long_comment), [(2, "no-assertion")], "a comment longer than 1 KiB before the name");
    }

    #[test]
    fn a_grouped_size_receiver_is_checked_for_later_shrinking() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    assert_eq!((xs).len(), 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), []);
        let cleared = src.replace("    assert!(xs", "    xs.clear();\n    assert!(xs");
        assert_eq!(hits(&cleared), [(6, "all-unguarded")]);
    }

    #[test]
    fn an_indexed_item_that_is_the_all_receiver_guards_nothing() {
        let src = "#[test]\nfn t() {\n    let rows = f();\n    assert!(rows[1].all(|n| n > 0));\n}\n";
        assert_eq!(hits(src), [(4, "all-unguarded")]);
        assert_eq!(hits(&src.replace("rows[1].all", "rows[1].by_ref().all")), [(4, "all-unguarded")], "an iterator taken from the item");
        let earlier =
            "#[test]\nfn t() {\n    let rows = f();\n    let _ = rows[1].all(|n| n > 0);\n    assert!(rows.iter().all(|r| r.end > 0));\n}\n";
        assert_eq!(hits(earlier), [], "an earlier access still shows the collection has items");
    }

    #[test]
    fn selector_closures_hide_only_their_own_parameters() {
        assert_eq!(selector_locals("r.items(café, |j| j > 0, i)"), ["café", "i"], "a non-ASCII name before a closure");
        assert_eq!(selector_locals("r.items(i, |i| i > 0)"), ["i"]);
        assert_eq!(selector_locals("r.items(|i| i > 0)"), Vec::<&str>::new());
        assert_eq!(selector_locals("r.items(|i| i > 0, i)"), ["i"], "a selector after the closure");
    }

    #[test]
    fn a_selector_after_a_closure_with_the_same_name_is_tracked() {
        let local = "#[test]\nfn t() {\n    let mut i = 1;\n    let got: Vec<u32> = r.items(|i| i > 0, i).iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(|i| i > 0, i).iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(local), [], "an unchanged selector");
        let changed = local.replace("    assert!(r.items", "    i = 0;\n    assert!(r.items");
        assert_eq!(hits(&changed), [(7, "all-unguarded")], "a selector changed after the snapshot");
        let cafe = local.replace("mut i = 1", "mut café = 1").replace("i > 0, i)", "i > 0, café)");
        assert_eq!(hits(&cafe), [], "an unchanged non-ASCII selector");
        let cafe_changed = cafe.replace("    assert!(r.items", "    café = 0;\n    assert!(r.items");
        assert_eq!(hits(&cafe_changed), [(7, "all-unguarded")], "a non-ASCII selector changed after the snapshot");
    }

    #[test]
    fn a_selector_local_before_a_bitwise_or_is_tracked() {
        let local = "#[test]\nfn t() {\n    let mut i = 1;\n    let got: Vec<u32> = r.items(i | 0).iter().map(|j| j.n).collect();\n    assert_eq!(got, vec![1]);\n    assert!(r.items(i | 0).iter().all(|j| j.ok));\n}\n";
        assert_eq!(hits(local), [], "an unchanged bitwise selector");
        let changed = local.replace("    assert!(r.items", "    i = 0;\n    assert!(r.items");
        assert_eq!(hits(&changed), [(7, "all-unguarded")], "a bitwise selector changed after the snapshot");
    }

    #[test]
    fn a_count_whose_initializer_shrinks_its_collection_guards_nothing() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    let n = xs.len() + { xs.clear(); 0 };\n    assert_eq!(n, 1);\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), [(6, "all-unguarded")]);
        assert_eq!(hits(&src.replace(" + { xs.clear(); 0 }", "")), [], "a plain count");
        assert_eq!(hits(&src.replace("xs.len() + { xs.clear(); 0 }", "xs.as_mut_slice().len()")), [], "a view taken for the read");
        assert_eq!(hits(&src.replace("xs.len() + { xs.clear(); 0 }", "xs.drain(..).count()")), [(6, "all-unguarded")], "a count of drained items");
    }

    #[test]
    fn a_double_borrow_of_a_status_is_not_a_conjunction() {
        let src = "#[test]\nfn t() {\n    let status = Command::new(\"cp\").arg(src).arg(&destination).status().unwrap();\n    assert_eq!(&&status.success(), &&true);\n}\n";
        assert_eq!(hits(src), [(2, "exit-status-only")]);
        let both = src.replace("assert_eq!(&&status.success(), &&true)", "assert!(status.success() && destination.exists())");
        assert_eq!(hits(&both), []);
    }

    #[test]
    fn a_nested_function_with_a_non_ascii_name_is_not_polling() {
        let src = "fn wait() {\n    let t0 = Instant::now();\n    while t0.elapsed() < D {\n        fn vérifier() { probe(); }\n        thread::sleep(D);\n    }\n}\n";
        assert_eq!(hits(src).iter().filter(|h| h.1 == "sleep").count(), 1);
        let called = src.replace("        thread::sleep", "        vérifier();\n        thread::sleep");
        assert_eq!(hits(&called).iter().filter(|h| h.1 == "sleep").count(), 0, "a call to the function polls");
    }

    #[test]
    fn a_generic_tuple_constructor_resolves_its_fields() {
        let src = "#[test]\nfn t() {\n    let pair = Pair::<Input>(Input { n: 5 });\n    assert_eq!(pair.0.clone().n, 6);\n}\n";
        assert_eq!(only("fixture-only", src), []);
        let primitive = "#[test]\nfn t() {\n    let pair = Pair::<u8>(5);\n    assert_eq!(pair.0.to_string(), \"5\");\n}\n";
        assert_eq!(only("fixture-only", primitive), [(2, "fixture-only")]);
    }

    #[test]
    fn a_braced_const_argument_is_not_a_loop_body() {
        let body = b"for n in results::<{ 1 + 1 }>() { use_it(n) }";
        let before = body.windows(6).position(|w| w == b"use_it").unwrap_or(0);
        assert_eq!(for_binding(body, "n", before), Some(0));
        let inner = body.windows(5).position(|w| w == b"1 + 1").unwrap_or(0);
        assert_eq!(for_binding(body, "n", inner), None, "the binding is not in scope in the iterator");
        let src = "#[test]\nfn t() {\n    let n = 0;\n    for n in results::<{ 1 + 1 }>() {\n        assert_eq!(n, 1);\n    }\n}\n";
        assert_eq!(only("fixture-only", src), []);
        let qualified = src.replace("results::<{ 1 + 1 }>()", "<Producer as Make<{ 1 + 1 }>>::items()");
        assert_eq!(only("fixture-only", &qualified), [], "a const argument in a qualified path");
        let body = b"for n in <Producer as Make<{ 1 + 1 }>>::items() { use_it(n) }";
        let before = body.windows(6).position(|w| w == b"use_it").unwrap_or(0);
        assert_eq!(for_binding(body, "n", before), Some(0));
    }

    #[test]
    fn a_redirected_command_does_not_reach_the_environment_file_writer() {
        let none = Vec::<String>::new();
        let redirected = "  echo \"MY_SAMPLES=fixtures\" >/dev/null |& tee -a \"$GITHUB_ENV\"";
        assert_eq!(upper_words(redirected).collect::<Vec<_>>(), none);
        assert_eq!(upper_words(&redirected.replace('"', "")).collect::<Vec<_>>(), none, "an unquoted assignment");
        assert_eq!(upper_words(&redirected.replace(">/dev/null ", "")).collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert_eq!(upper_words(&redirected.replace(">/dev/null", "2>/dev/null")).collect::<Vec<_>>(), ["MY_SAMPLES"], "standard error only");
    }

    #[test]
    fn env_reads_assignments_only_before_its_child_command() {
        let child = "run: /usr/bin/env printf '%s\\n' \"MY_SAMPLES=fixtures\"";
        assert_eq!(upper_words(child).collect::<Vec<_>>(), Vec::<String>::new());
        let options = "run: env -u HOME \"MY_SAMPLES=fixtures\" cargo test";
        assert_eq!(upper_words(options).collect::<Vec<_>>(), ["MY_SAMPLES"]);
    }

    #[test]
    fn a_pipe_at_the_end_of_a_line_continues_the_pipeline() {
        let block = "run: |\n  echo \"MY_SAMPLES=fixtures\" |&\n  tee -a \"$GITHUB_ENV\"\n";
        assert_eq!(upper_words(block).collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert_eq!(upper_words(&block.replace("|&", "|")).collect::<Vec<_>>(), ["MY_SAMPLES"], "a plain pipe");
        assert_eq!(upper_words(&block.replace(" |&", "")).collect::<Vec<_>>(), Vec::<String>::new(), "two separate commands");
    }

    #[test]
    fn a_line_continuation_inside_a_name_is_removed() {
        assert_eq!(upper_words("run: \"export MY_\\\\\\nSAMPLES=x\"").collect::<Vec<_>>(), ["MY_SAMPLES"]);
        assert_eq!(shell_code("export MY_\\\nSAMPLES=x"), "export MY_SAMPLES=x");
        assert_eq!(shell_code("echo 'MY_\\\nSAMPLES=x'"), "echo 'MY_\\\nSAMPLES=x'", "inside single quotes");
        assert_eq!(shell_code("echo a\\ b"), "echo a\\ b", "an escaped space");
    }

    #[test]
    fn a_closure_name_is_read_whole() {
        let src = "#[test]\nfn t() {\n    let NAME = || assert_eq!(compute(), 1);\n}\n";
        for name in [format!("_{}", "e".repeat(1100)), "_e\u{301}".to_owned()] {
            let unused = src.replace("NAME", &name);
            assert_eq!(hits(&unused), [(2, "no-assertion")], "{}", name.len());
            assert_eq!(hits(&unused.replace(";\n}", &format!(";\n    {name}();\n}}"))), [], "a called closure");
        }
    }

    #[test]
    fn a_unary_operator_belongs_to_the_cast_operand() {
        assert_eq!(norm_values(b"-Kind::A as i8"), "[-Kind::A][0]");
        assert_eq!(norm_values(b"!Flag::On as u8"), "[!Flag::On][0]");
        assert_eq!(norm_values(b"-(Kind::A as i8)"), "-([Kind::A][0])");
        assert_eq!(norm_values(b"a - Kind::A as i8"), "a-[Kind::A][0]");
    }

    #[test]
    fn a_call_inside_a_discarded_closure_does_not_run_a_closure() {
        let src = "#[test]\nfn t() {\n    let run = || assert_eq!(compute(), 1);\n    let _ = || run();\n}\n";
        assert_eq!(hits(src), [(2, "no-assertion")]);
        assert_eq!(hits(&src.replace("let _ = || run();", "run();")), [], "a call from the test");
        assert_eq!(hits(&src.replace("let _ = || run();", "let _ = wrap(|| run());")), [], "a closure passed on");
    }

    #[test]
    fn a_future_passed_to_drop_runs_no_assertion() {
        let made = "#[test]\nfn t() {\n    let run = async || { assert_eq!(f(), 1); };\n    std::mem::drop(run());\n}\n";
        assert_eq!(hits(made), [(2, "no-assertion")]);
        assert_eq!(hits(&made.replace("std::mem::drop", "drop")), [(2, "no-assertion")]);
        assert_eq!(hits(&made.replace("std::mem::drop", "block_on")), [], "a wrapper that can run it");
        assert_eq!(hits(&made.replace("std::mem::drop", "x.drop")), [], "a method named drop");
    }

    #[test]
    fn a_size_check_of_a_call_result_is_not_a_check_of_its_argument() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    assert_eq!(fallback(xs).len(), 1);\n    xs.clear();\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(src), hits(&src.replace("fallback(xs)", "fallback()")), "read like a call without the local");
        let negated =
            "#[test]\nfn t() {\n    let mut xs = f();\n    assert!(!(xs).is_empty());\n    xs.clear();\n    assert!(xs.iter().all(|x| *x > 0));\n}\n";
        assert_eq!(hits(negated), [(6, "all-unguarded")], "a negated grouped receiver");
    }

    #[test]
    fn a_grouped_length_check_keeps_its_bound() {
        let src = "#[test]\nfn t() {\n    let xs = f();\n    assert_eq!((xs).len(), 2);\n    assert!(xs.windows(2).all(|w| w[0] < w[1]));\n}\n";
        assert_eq!(hits(src), []);
        assert_eq!(hits(&src.replace("len(), 2", "len(), 1")), [(5, "all-unguarded")], "one item gives no window");
    }

    #[test]
    fn an_index_shows_only_as_many_items_as_it_reads() {
        let src = "#[test]\nfn t() {\n    let xs = f();\n    let _ = xs[0];\n    assert!(xs.windows(2).all(|w| w[0] < w[1]));\n}\n";
        assert_eq!(hits(src), [(5, "all-unguarded")]);
        assert_eq!(hits(&src.replace("xs[0]", "xs[1]")), [], "a second item");
    }

    #[test]
    fn a_later_index_after_growth_guards_nothing() {
        let src = "#[test]\nfn t() {\n    let mut xs = f();\n    assert!(xs.iter().all(|v| *v > 0));\n    xs.push(1);\n    let _ = xs[0];\n}\n";
        assert_eq!(hits(src), [(4, "all-unguarded")]);
        assert_eq!(hits(&src.replace("    xs.push(1);\n", "")), [], "an unchanged collection");
    }

    #[test]
    fn a_turbofish_comma_does_not_end_a_selector_closure() {
        assert_eq!(selector_locals("r.items(|i| pick::<u8, u16>(i))"), Vec::<&str>::new());
        assert_eq!(selector_locals("r.items(|i| pick::<u8, u16>(i), j)"), ["j"]);
    }

    #[test]
    fn a_count_through_by_ref_consumes_its_source() {
        let src =
            "#[test]\nfn t() {\n    let mut xs = f();\n    let n = xs.by_ref().count();\n    assert_eq!(n, 1);\n    assert!(xs.all(|x| x > 0));\n}\n";
        assert_eq!(hits(src), [(6, "all-unguarded")]);
        assert_eq!(hits(&src.replace("by_ref().count()", "by_ref().len()")), [], "a length read");
    }

    #[test]
    fn a_saved_count_guards_only_its_own_collection() {
        let src = "#[test]\nfn t() {\n    let xs = f();\n    let ys = g();\n    let n = xs.len();\n    assert_eq!(n, 1);\n    assert!(ys.iter().all(|y| *y > 0));\n}\n";
        assert_eq!(hits(src), [(7, "all-unguarded")]);
        assert_eq!(hits(&src.replace("ys.iter()", "xs.iter()")), [], "the counted collection");
        let windows = src.replace("ys.iter().all(|y| *y > 0)", "xs.windows(2).all(|w| w[0] < w[1])");
        assert_eq!(hits(&windows), [(7, "all-unguarded")], "one item gives no window");
        assert_eq!(hits(&windows.replace("(n, 1)", "(n, 2)")), [], "two items");
        let item = windows.replace("xs.len()", "xs.first().copied().unwrap_or(0)").replace("(n, 1)", "(n, 2)");
        assert_eq!(hits(&item), [(7, "all-unguarded")], "an item compared with 2 is not a count of 2");
    }

    #[test]
    fn a_compound_check_compared_with_true_is_not_status_only() {
        let src = "#[test]\nfn t() {\n    let status = Command::new(\"cp\").arg(src).arg(&destination).status().unwrap();\n    assert!((status.success() && destination.exists()) == true);\n}\n";
        assert_eq!(hits(src), []);
        let alternative = src.replace("status.success() && destination", "status.success() || destination");
        assert_eq!(hits(&alternative), [(2, "exit-status-only")]);
        assert_eq!(hits(&src.replace("(status.success() && destination.exists())", "status.success()")), [(2, "exit-status-only")]);
    }

    #[test]
    fn a_shift_inside_a_const_argument_leaves_no_generic_list_open() {
        assert_eq!(generic_depth(b"N::<{1<<2}>::VALUE"), 0);
        assert_eq!(generic_depth(b"None::<Vec<Amount>"), 1);
    }

    #[test]
    fn every_grouping_layer_is_unwrapped_before_a_field() {
        let src = "#[test]\nfn t() {\n    let pair = ((Pair(Input { n: 5 })));\n    assert_eq!(pair.0.clone().n, 6);\n}\n";
        assert_eq!(only("fixture-only", src), []);
        let primitive = "#[test]\nfn t() {\n    let pair = ((Pair(5)));\n    assert_eq!(pair.0.to_string(), \"5\");\n}\n";
        assert_eq!(only("fixture-only", primitive), [(2, "fixture-only")]);
    }

    #[test]
    fn a_raw_identifier_is_not_a_block_keyword() {
        let body = b"for n in r#loop() { use_it(n) }";
        let before = body.windows(6).position(|w| w == b"use_it").unwrap_or(0);
        assert_eq!(for_binding(body, "n", before), Some(0));
        let src = "#[test]\nfn t() {\n    let n = 0;\n    for n in r#loop() {\n        assert_eq!(n, 1);\n    }\n}\n";
        assert_eq!(only("fixture-only", src), []);
    }
}
