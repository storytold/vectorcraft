//! The `unseeded-random` rule: test code whose random input the seed of the test run does not set.
//!
//! `.cargo/config.toml` gives every test run one `PROPTEST_RNG_SEED`, and the scheduled runs take a
//! new one ([`crate::test_seed`]). A test that takes its random numbers from the system gets new
//! inputs on every run, so a bug that is already on main can fail a change that has nothing to do with
//! it, and the log does not say how to repeat the failure. A test that writes its own `RngSeed` never
//! sees the inputs of the scheduled runs.
//!
//! The rule reports the names of the generators that take their seed from the system
//! (`thread_rng`, `from_os_rng`, `TestRng::hardware_rng`), the functions of `rand` and `getrandom`
//! that do (`rand::rng()`, also imported), `RandomState::new()`, and `RngSeed::Random` and
//! `RngSeed::Fixed`. It does not report a generator with a seed that the test writes, such as
//! `StdRng::seed_from_u64(7)` or `TestRunner::deterministic()`, or the order of a `HashMap`.
//!
//! [`check`] reads the files that set the seed, on every run: `.cargo/config.toml` has to give a fixed
//! number, and a workflow that a pull request or a push starts must not name the variable at all, in a
//! comment either, unless the line has a reason. So the check does not have to read shell code.

use std::path::Path;

use super::{
    ALLOW, File, Hit, MAX_FILE, Rule, calls_at, cfg_requires_test, cfgs_at, in_regions, in_use, is_ident, matching, read_small, skip_ws, words,
    workflow_code,
};
use crate::test_seed::{VAR, fixed};

/// Generators, and constructors of them, that take their seed from the system.
const SYSTEM: &[&str] = &["thread_rng", "ThreadRng", "from_entropy", "from_os_rng", "try_from_os_rng", "hardware_rng", "OsRng", "SysRng"];

/// Names that count only after the module or type before them.
const MEMBERS: &[(&str, &[&str])] = &[
    ("rand", &["rng", "random", "random_bool", "random_iter", "random_range", "random_ratio", "fill"]),
    ("getrandom", &["fill", "fill_uninit", "u32", "u64"]),
    ("RandomState", &["new", "default"]),
    ("RngSeed", &["Random", "Fixed"]),
];

/// Where Cargo takes the fixed seed from.
const CONFIG: &str = ".cargo/config.toml";

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let m = &file.m;
    let loaded_by_tests = module_cfgs.iter().any(|pred| cfg_requires_test(pred.as_bytes()));
    let system = SYSTEM.iter().flat_map(|name| words(m, name.as_bytes(), 0, m.len()).into_iter().map(move |at| (at, (*name).to_owned())));
    let members = MEMBERS.iter().flat_map(|&(owner, names)| {
        let owners = words(m, owner.as_bytes(), 0, m.len()).into_iter();
        owners.flat_map(move |at| members_at(m, at + owner.len(), names).into_iter().map(move |(at, name)| (at, format!("{owner}::{name}"))))
    });
    // With an import that only the tests have, `#[cfg(test)] use rand::rng;`.
    let in_tests = |at| in_regions(&file.regions, at) || cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| cfg_requires_test(pred.as_bytes()));
    let (mut found, ships): (Vec<_>, Vec<_>) = system.chain(members).partition(|&(at, _)| loaded_by_tests || in_tests(at));
    for (at, name) in ships {
        // The tests do not have an import under `#[cfg(not(test))]`.
        if !cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| !words(pred.as_bytes(), b"test", 0, pred.len()).is_empty()) {
            found.extend(calls_of_import(m, at, &in_tests).into_iter().map(|call| (call, name.clone())));
        }
    }
    found.sort();
    // One hit for `getrandom::fill` and `OsRng` on the same line.
    found.dedup_by_key(|(at, _)| file.lines.of(*at));
    found
        .into_iter()
        .map(|(at, name)| file.hit(at, Rule::UnseededRandom, file.test_at(at), format!("uses `{name}`, so {VAR} does not set its random input")))
        .collect()
}

/// The calls in tests of the function whose name is at `at`, when that is in a `use` at the top level
/// of the file: `os_seed()` for `use getrandom::u64 as os_seed;`. The code that ships may have the
/// import, and its tests get it with `use super::*`.
fn calls_of_import(m: &[u8], at: usize, in_tests: &dyn Fn(usize) -> bool) -> Vec<usize> {
    // Where the `use` around a name starts. An attribute can come before it.
    let import = |at: usize| words(m, b"use", 0, at).last().copied().filter(|&start| in_use(&m[start..], at - start));
    let Some(start) = import(at) else { return vec![] };
    let count = |brace: u8| m[..start].iter().filter(|&&c| c == brace).count();
    if count(b'{') != count(b'}') {
        return vec![];
    }
    let ident = |at: usize| &m[at..at + m[at..].iter().take_while(|&&c| is_ident(c)).count()];
    let mut local = ident(at);
    let next = skip_ws(m, at + local.len());
    if ident(next) == b"as" {
        local = ident(skip_ws(m, next + "as".len()));
    }
    let follows = |at: usize, before: &str| m[..at].trim_ascii_end().ends_with(before.as_bytes());
    // An import of the tests takes the name from elsewhere, unless it is `use super::os_seed`.
    let imports_other = |at: usize| {
        import(at).is_some_and(|start| {
            let from_super = m[skip_ws(m, start + "use".len())..].starts_with(b"super::");
            !from_super || follows(at, "as") || follows(at, "::") && !follows(at, "super::")
        })
    };
    // The tests have a function, a closure or an import of their own with the name. A call with
    // `super::` does not take that one.
    let own = |at: usize| in_tests(at) && (follows(at, "fn") || follows(at, "let") || imports_other(at));
    let shadowed = words(m, local, 0, m.len()).into_iter().any(own);
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(at, name, method)| {
        let reaches = follows(*at, "super::") || !shadowed && !follows(*at, "::");
        name.as_bytes() == local && !method && reaches && in_tests(*at)
    });
    calls.map(|(at, _, _)| at).collect()
}

/// Those of `names` that the path going on at `from` names, with their places: `::rng`, or each one
/// in the `::{Rng, random, rng}` of a `use`, whose lines can change one by one.
fn members_at(m: &[u8], from: usize, names: &[&'static str]) -> Vec<(usize, &'static str)> {
    let colons = skip_ws(m, from);
    if !m[colons..].starts_with(b"::") {
        return vec![];
    }
    let at = skip_ws(m, colons + "::".len());
    if m.get(at) == Some(&b'{') {
        let Some(close) = matching(m, at) else { return vec![] };
        let found = names.iter().flat_map(|&name| words(m, name.as_bytes(), at, close).into_iter().map(move |at| (at, name)));
        // `Rng as random` imports `Rng`.
        return found.filter(|&(at, _)| !m[..at].trim_ascii_end().ends_with(b" as")).collect();
    }
    let len = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    names.iter().filter(|name| name.as_bytes() == &m[at..at + len]).map(|&name| (at, name)).collect()
}

/// Fails when a test run of a pull request or of a push would not get the fixed seed. `files` are the
/// files of the repository.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    let mut texts = vec![];
    for path in files.iter().filter(|path| *path == CONFIG || is_workflow(path)) {
        let text = read_small(root, path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        texts.push((path.as_str(), text));
    }
    let problems = problems(&texts);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

fn is_workflow(path: &str) -> bool {
    path.starts_with(".github/workflows/") && (path.ends_with(".yml") || path.ends_with(".yaml"))
}

fn problems(texts: &[(&str, String)]) -> Vec<String> {
    let mut problems = vec![];
    if !texts.iter().any(|(path, text)| *path == CONFIG && fixed(text).is_some()) {
        problems.push(format!(
            "{CONFIG}: `[env]` has no line `{VAR} = \"<number>\"`, so the property tests of a pull request get new random inputs on every run"
        ));
    }
    for (path, text) in texts.iter().filter(|(path, text)| is_workflow(path) && runs_on_changes(text)) {
        let mut above = "";
        for (i, line) in text.lines().enumerate() {
            let named = !words(line.as_bytes(), VAR.as_bytes(), 0, line.len()).is_empty();
            if named && !has_reason(line) && !(above.trim_start().starts_with('#') && has_reason(above)) {
                problems.push(format!(
                    "{path}:{}: names {VAR}, in a workflow that a pull request or a push starts. Leave it out: {CONFIG} has the fixed seed, and `cargo xtask` gives a scheduled run a new one. If the line has to name it, write `# {ALLOW}{} <reason>` on the line above",
                    i + 1,
                    Rule::UnseededRandom.id()
                ));
            }
            above = line;
        }
    }
    problems
}

/// Whether a line of a workflow has the comment that exempts from this rule, with a reason.
fn has_reason(line: &str) -> bool {
    let Some((_, rest)) = line.split_once(&format!("# {ALLOW}")) else { return false };
    let mut words = rest.split_whitespace();
    words.next() == Some(Rule::UnseededRandom.id()) && words.next().is_some()
}

/// Whether a pull request, a push or another workflow starts the workflow.
fn runs_on_changes(workflow: &str) -> bool {
    // `"on":` is the same key as `on:`.
    workflow.lines().map(|line| workflow_code(line).trim().replace(['"', '\''], "")).any(|line| {
        let events = ["pull_request", "pull_request_target", "push", "workflow_call", "merge_group"];
        match line.strip_prefix("on:") {
            Some(list) => list.split(|c: char| !c.is_ascii_lowercase() && c != '_').any(|event| events.contains(&event)),
            None => line.trim_start_matches("- ").split(':').next().is_some_and(|key| events.contains(&key.trim())),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::*;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule == Rule::UnseededRandom).collect()
    }

    fn in_test(body: &str) -> Vec<String> {
        hits_in("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn random_input_that_the_seed_does_not_set_is_reported() {
        for (body, name) in [
            ("let n: u8 = rand::thread_rng().gen();", "thread_rng"),
            ("let mut rng = rand::rng();", "rand::rng"),
            ("let n: u8 = rand::random();", "rand::random"),
            ("use rand::{Rng as _, rng};", "rand::rng"),
            ("let mut rng = StdRng::from_entropy();", "from_entropy"),
            ("let mut rng = StdRng::from_os_rng();", "from_os_rng"),
            ("getrandom::fill(&mut bytes).unwrap();", "getrandom::fill"),
            ("let mut h = RandomState::new().build_hasher();", "RandomState::new"),
            ("let mut r = TestRunner::new_with_rng(config, TestRng::hardware_rng(RngAlgorithm::ChaCha));", "hardware_rng"),
            ("let config = ProptestConfig { rng_seed: RngSeed::Random, ..ProptestConfig::default() };", "RngSeed::Random"),
            ("let config = ProptestConfig { rng_seed: RngSeed::Fixed(3), ..ProptestConfig::default() };", "RngSeed::Fixed"),
        ] {
            assert_eq!(in_test(body), [format!("uses `{name}`, so PROPTEST_RNG_SEED does not set its random input")], "{body}");
        }
    }

    #[test]
    fn a_config_that_reads_the_seed_or_a_seed_in_the_test_is_not_reported() {
        for body in [
            "let config = ProptestConfig { failure_persistence: None, ..ProptestConfig::default() };",
            "let config = ProptestConfig::with_cases(32);",
            "let mut r = TestRunner::new(ProptestConfig::default());",
            "let mut r = TestRunner::deterministic();",
            "let mut rng = StdRng::seed_from_u64(7);",
            "let mut rng = rand::rngs::StdRng::seed_from_u64(7);",
            "use rand::{Rng as _, rngs::StdRng};",
            "use rand::{Rng as random, rngs::StdRng};",
            "let refused = seed_from(Err(getrandom::Error::UNSUPPORTED));",
            "let text = \"rand::rng()\"; // thread_rng",
        ] {
            assert_eq!(in_test(body), [""; 0], "{body}");
        }
    }

    #[test]
    fn a_name_added_to_a_long_import_is_a_change_of_the_hit() {
        let src = "use rand::{\n    Rng as _,\n    rng,\n};\n#[test]\nfn t() {\n    assert_eq!(f(rng()), 1);\n}\n";
        assert_eq!(hits_in("crates/x/src/tests.rs", src).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        // Each name has a hit on its own line, so one added below another is reported too.
        let src = "use getrandom::{\n    Error,\n    fill,\n    u64,\n};\n#[test]\nfn t() {\n    assert_eq!(f(u64()), 1);\n}\n";
        let found = hits_in("crates/x/src/tests.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3, 4]);
        assert!(found.iter().any(|h| touches(h, Some(&[4].into()))));
        assert!(!found.iter().any(|h| touches(h, Some(&[2].into()))));
    }

    #[test]
    fn code_that_ships_may_use_random_numbers() {
        let ships = "fn key() -> u64 {\n    RandomState::new().build_hasher().finish()\n}\n";
        assert!(hits_in("crates/x/src/key.rs", ships).is_empty());
        assert_eq!(hits_in("crates/testkit/src/key.rs", ships).len(), 1, "a helper of tests");
        let import = "use getrandom::u64 as seed;\n";
        assert!(hits_in("crates/x/src/key.rs", import).is_empty());
        assert_eq!(hits_in("crates/x/src/key.rs", &format!("#[cfg(test)]\n{import}")).len(), 1, "an import of the tests");
        let ctx = Ctx { module_cfgs: [("crates/x/src/key.rs".to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(lint_file("crates/x/src/key.rs", ships, &ctx).iter().filter(|h| h.rule == Rule::UnseededRandom).count(), 1);
    }

    #[test]
    fn a_test_that_calls_a_function_imported_for_the_code_that_ships_is_reported() {
        let found = |import: &str, body: &str| {
            let src = format!("{import}\nfn key() -> u64 {{\n    os_seed()\n}}\n#[cfg(test)]\nmod tests {{\n    use super::*;\n    {body}\n}}\n");
            hits_in("crates/x/src/key.rs", &src).into_iter().map(|h| (h.line, h.note)).collect::<Vec<_>>()
        };
        let test = "#[test]\n    fn t() {\n        assert_eq!(f(os_seed()), 1);\n    }";
        for (import, name) in [
            ("use getrandom::u64 as os_seed;", "getrandom::u64"),
            ("pub(crate) use getrandom::{fill, u64 as os_seed};", "getrandom::u64"),
            ("use rand::thread_rng as os_seed;", "thread_rng"),
        ] {
            let note = format!("uses `{name}`, so PROPTEST_RNG_SEED does not set its random input");
            assert_eq!(found(import, test), [(10, note)], "{import}");
        }
        let body = "#[test]\n    fn t() {\n        assert_eq!(f(super::random::<u8>()), 1);\n    }";
        assert_eq!(found("use rand::random;", body).len(), 1, "the name of the import, with a path and a type");
        let import = "use getrandom::u64 as os_seed;";
        assert_eq!(found(&format!("#[cfg(unix)] {import}"), test).len(), 1, "an import with an attribute");
        assert_eq!(found(import, &format!("use super::{{key, os_seed}};\n    {test}")).len(), 1, "the tests import it by name");
        let own = "fn u() {\n        let os_seed = || 7;\n        assert_eq!(f(super::os_seed()), os_seed());\n    }";
        assert_eq!(found(import, own).len(), 1, "a closure with the name does not hide the call with a path");
        for (import, body) in [
            (import, "use other::os_seed;\n    #[test]\n    fn t() {\n        assert_eq!(f(os_seed()), 1);\n    }"),
            (import, "use super::fake::os_seed;\n    #[test]\n    fn t() {\n        assert_eq!(f(os_seed()), 1);\n    }"),
            ("use getrandom::u64 as os_seed;", "#[test]\n    fn t() {\n        assert_eq!(key.os_seed() + other::os_seed(), 1);\n    }"),
            ("use getrandom::u64 as os_seed;", "fn os_seed() -> u64 { 7 }\n    #[test]\n    fn t() {\n        assert_eq!(f(os_seed()), 1);\n    }"),
            ("#[cfg(not(test))]\nuse getrandom::u64 as os_seed;", test),
            ("fn other() {\n    use getrandom::u64 as os_seed;\n}", test),
            ("use seeds::u64 as os_seed;", test),
        ] {
            assert_eq!(found(import, body), [], "{import} {body}");
        }
    }

    #[test]
    fn the_hit_is_on_the_line_of_the_source_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    let a = 1;\n    let b: u8 = rand::random();\n    assert_eq!(f(b), a);\n}\n";
        let found = hits_in("crates/x/src/tests.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")]);
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(!touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unseeded-random") && failed.contains("ProptestConfig::default()"), "{failed}");
        let allowed = src.replace("    let b", "    // test-lint: allow unseeded-random the test checks that two keys differ\n    let b");
        assert_ne!(src, allowed);
        assert!(hits_in("crates/x/src/tests.rs", &allowed).is_empty());
    }

    #[test]
    fn the_cargo_configuration_has_to_give_a_fixed_number() {
        let check = |config: &str| problems(&[(CONFIG, config.to_owned())]);
        assert_eq!(check("[alias]\nx = \"run\"\n\n[env] # for tests\nPROPTEST_RNG_SEED = \"15\" # any number\n"), [""; 0]);
        for config in [
            "",
            "PROPTEST_RNG_SEED = \"15\"\n",
            "[env]\n# PROPTEST_RNG_SEED = \"15\"\n",
            "[env]\nA = \"1\"\n[other]\nPROPTEST_RNG_SEED = \"15\"\n",
            "[env]\nPROPTEST_RNG_SEED = \"random\"\n",
            // A scheduled run could not replace it.
            "[env]\nPROPTEST_RNG_SEED = { value = \"15\", force = true }\n",
        ] {
            let found = check(config);
            assert!(matches!(&found[..], [one] if one.contains("`[env]` has no line")), "{config}: {found:?}");
        }
        assert_eq!(problems(&[]).len(), 1, "no configuration at all");
    }

    #[test]
    fn a_workflow_of_a_pull_request_must_not_name_the_seed() {
        let lines = |on: &str, line: &str| {
            let workflow = format!("{on}\njobs:\n  test:\n    {line}\n");
            problems(&[(CONFIG, "[env]\nPROPTEST_RNG_SEED = \"15\"\n".to_owned()), (".github/workflows/t.yml", workflow)])
        };
        for line in [
            "PROPTEST_RNG_SEED: ${{ github.run_id }}",
            "PROPTEST_RNG_SEED: \"\"",
            "PROPTEST_RNG_SEED: \"7}\"",
            "env: { PROPTEST_RNG_SEED: \"${PROPTEST_RNG_SEED}\" }",
            "- run: PROPTEST_RNG_SEED=$RANDOM cargo test",
            "- run: PROPTEST_RNG_SEED=\"7\"random cargo test",
            "- run: $env:PROPTEST_RNG_SEED = Get-Random",
            "- run: echo \"PROPTEST_RNG_SEED=42 invalid\" >> \"$GITHUB_ENV\"",
            "- run: |\n        {\n          echo \"PROPTEST_RNG_SEED=$RANDOM\"\n        } >> \"$GITHUB_ENV\"",
            "- run: |\n        export \"$(\n          case yes in\n            yes)\n              echo \"PROPTEST_RNG_SEED=random\";;\n          esac\n        )\"\n        cargo test",
            // The lint does not read the shell, so a number, a printed seed and a comment count too.
            "PROPTEST_RNG_SEED: \"7\"",
            "- run: echo \"PROPTEST_RNG_SEED=$RANDOM\"",
            "- run: cargo test # PROPTEST_RNG_SEED=$RANDOM",
            // A comment that exempts needs the rule, a reason and the line right above.
            "# test-lint: allow unseeded-random\n    PROPTEST_RNG_SEED: \"7\"",
            "# test-lint: allow wall-clock the test needs it\n    PROPTEST_RNG_SEED: \"7\"",
            "# test-lint: allow unseeded-random the test needs it\n    A: 1\n    PROPTEST_RNG_SEED: \"7\"",
            "A: 1 # test-lint: allow unseeded-random the test needs it\n    PROPTEST_RNG_SEED: \"7\"",
        ] {
            for on in ["on:\n  pull_request:\n    paths: [a]", "on:\n  push:", "\"on\": [push, pull_request]", "on: pull_request"] {
                let found = lines(on, line);
                assert!(matches!(&found[..], [one] if one.starts_with(".github/workflows/t.yml:")), "{on} {line}: {found:?}");
            }
            assert_eq!(lines("on:\n  schedule:\n    - cron: \"1 2 * * *\"", line), [""; 0], "{line}");
        }
        for line in [
            "- run: cargo test",
            "- run: OTHER_PROPTEST_RNG_SEED=random cargo test",
            "- run: PROPTEST_RNG_SEEDS=random cargo test",
            "# test-lint: allow unseeded-random the log shows the seed\n    - run: echo \"$PROPTEST_RNG_SEED\"",
            "- run: echo \"$PROPTEST_RNG_SEED\" # test-lint: allow unseeded-random the log shows the seed",
        ] {
            assert_eq!(lines("on: pull_request", line), [""; 0], "{line}");
        }
    }
}
