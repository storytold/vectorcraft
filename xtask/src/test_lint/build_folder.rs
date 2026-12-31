//! The `build-folder` rule: a test that reads the checkout through the folder it was compiled in.
//!
//! `env!("CARGO_MANIFEST_DIR")` is a text of the machine that compiles the test. CI compiles the Windows tests on
//! another machine than the one that runs them, so a file under that path does not exist there. Cargo and nextest
//! give the folder of the crate to each test that they start, in the variable of the same name.
//!
//! In test code, the rule reports an `env!("CARGO_MANIFEST_DIR")` unless it is:
//!
//! - in the argument of `vectorcraft_testkit::crate_dir`, which reads the variable first;
//! - in the fallback of a read of the variable, as in `var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!(…).into())`;
//! - in an `include!`, `include_str!` or `include_bytes!`, which the compiler reads.
//!
//! It does not read build scripts and examples, which run where they are compiled. It misses the macro in the
//! `Some` arm of a `match` on the variable.

use std::cell::OnceCell;

use super::command_params::literal;
use super::flow::{Callable, Source, callables, receiver, source, whole_call};
use super::loops::test_only;
use super::undeclared_read::INCLUDES;
use super::{File, Hit, Rule, contains, enclosing_open, in_regions, is_ident, macro_calls, matching, plain_local, split_args};

const FOLDER: &str = "CARGO_MANIFEST_DIR";

/// The methods whose argument gives the value when the variable is not set.
const FALLS_BACK: [&str; 4] = ["unwrap_or", "unwrap_or_else", "or", "or_else"];
const MAPS_OR: [&str; 2] = ["map_or", "map_or_else"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(file.src, FOLDER.as_bytes()) {
        return vec![];
    }
    let m = &file.m;
    let in_test_module = module_cfgs.iter().any(|pred| test_only(pred));
    let calls = macro_calls(m, 0, m.len()).into_iter().filter(|call| call.name == "env" && (in_test_module || in_regions(&file.regions, call.at)));
    let functions = OnceCell::new();
    let all = || functions.get_or_init(|| callables(m)).as_slice();
    let found = calls.filter_map(|call| {
        // A second argument is the compiler's message for a variable that is not set.
        let &arg = call.args.first()?;
        let reads = literal(file.src, m, arg).is_some_and(|text| text == FOLDER) && !is_right(file, &all, call.at);
        let note = format!("`env!(\"{FOLDER}\")` is the folder of the machine that compiled the test");
        reads.then(|| Hit { last: file.lines.of(arg.1), ..file.hit(call.at, Rule::BuildFolder, file.test_at(call.at), note) })
    });
    found.collect()
}

/// Whether the brackets around `at` belong to a call that gives the folder at run time, or to one of [`INCLUDES`].
fn is_right<'a>(file: &File, all: &impl Fn() -> &'a [Callable], at: usize) -> bool {
    let m = &file.m;
    std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).any(|open| {
        let head = m[..open].trim_ascii_end();
        let included = head.strip_suffix(b"!").is_some_and(|head| INCLUDES.iter().any(|name| ends_with_word(head.trim_ascii_end(), name)));
        if included || ends_with_word(head, "crate_dir") {
            return true;
        }
        // The `else` of `if let Some(dir) = var_os(…) { dir } else {` belongs to the text before the first block.
        let block = head.strip_suffix(b"else").map(|head| head.trim_ascii_end()).filter(|head| head.ends_with(b"}"));
        let head = block.and_then(|block| enclosing_open(m, block.len() - 1)).map_or(head, |first| &m[..first]);
        // The expression up to the bracket, as in `std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(`.
        let start = expression_start(head);
        let in_first_arg = || matching(m, open).is_some_and(|close| split_args(m, open + 1, close).first().is_some_and(|&(_, end)| at < end));
        is_fallback(&file.src_norm((start, head.len())), block.is_some(), in_first_arg) || local_fallback(file, all, open, in_first_arg)
    })
}

/// Where the expression at the end of `head` starts: after the last `,`, `;` or bracket that is not in the parentheses
/// of a call in it, as the block of a closure is in `.map(|dir| { PathBuf::from(dir) })`.
fn expression_start(head: &[u8]) -> usize {
    let mut at = head.len();
    while let Some(&c) = head[..at].last() {
        match c {
            b',' | b';' | b'(' | b'[' | b'{' | b'}' => break,
            b')' | b']' => at = enclosing_open(head, at - 1).unwrap_or(0),
            _ => at -= 1,
        }
    }
    at
}

/// Whether the receiver of the fallback call starts with a local that reads the variable.
fn local_fallback<'a>(file: &File, all: &impl Fn() -> &'a [Callable], open: usize, in_first_arg: impl Fn() -> bool) -> bool {
    let m = &file.m;
    if m[open] != b'(' {
        return false;
    }
    let head = m[..open].trim_ascii_end();
    let method = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
    if !m[..method].trim_ascii_end().ends_with(b".") {
        return false;
    }
    let (from, _) = receiver(m, method);
    let chain = file.src_norm((from, open));
    let Some((name, rest)) = chain.split_once('.').filter(|(name, _)| plain_local(name)) else { return false };
    let Some(Source::Let(value)) = source(m, all(), name, from) else { return false };
    whole_call(m, value).is_some_and(|(_, name)| matches!(name.as_str(), "var_os" | "var"))
        && is_fallback(&format!("{}.{rest}", file.src_norm(value)), false, in_first_arg)
}

/// Whether the brackets after `before` hold what an expression gives without the variable: the argument of
/// `var_os(…).unwrap_or_else(`, the arms of `match var_os(…)`, or the `else` of a `let` that reads it. `in_else` is
/// whether they are the second block of an `if`.
fn is_fallback(before: &str, in_else: bool, in_first_arg: impl Fn() -> bool) -> bool {
    [format!("var_os(\"{FOLDER}\")"), format!("var(\"{FOLDER}\")")].iter().any(|read| {
        let Some((head, after)) = before.split_once(read.as_str()) else { return false };
        let mut rest = after;
        while let Some(call) = rest.strip_prefix('.') {
            let Some((_, args)) = call.split_once('(') else {
                return FALLS_BACK.contains(&call) || MAPS_OR.contains(&call) && in_first_arg();
            };
            let Some(close) = matching(call.as_bytes(), call.len() - args.len() - 1) else { return false };
            rest = &call[close + 1..];
        }
        match rest {
            "" => in_else || head.contains("match"),
            _ => rest == "else",
        }
    })
}

fn ends_with_word(head: &[u8], word: &str) -> bool {
    head.strip_suffix(word.as_bytes()).is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file};

    fn lines_in(path: &str, src: &str) -> Vec<usize> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "build-folder").map(|h| h.line).collect()
    }

    /// The lines with a hit in a test with `body`, whose first line is line 3.
    fn found(body: &str) -> Vec<usize> {
        lines_in("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n{body}\n}}\n"))
    }

    #[test]
    fn a_path_from_the_compiled_folder_is_reported() {
        for body in [
            "let dir = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../assets\");",
            "let dir = PathBuf::from(env!(\"CARGO_MANIFEST_DIR\"));",
            "let dir = PathBuf::from(env!(\"CARGO_MANIFEST_DIR\", \"run this with Cargo\"));",
            "let text = fs::read(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/lib.rs\")).unwrap();",
            "let dir: PathBuf = std::env!(\"CARGO_MANIFEST_DIR\").into();",
            // The variable of another statement.
            "let dir = env!(\"CARGO_MANIFEST_DIR\"); let own = std::env::var_os(\"CARGO_MANIFEST_DIR\");",
            "let own = std::env::var_os(\"CARGO_MANIFEST_DIR\"); let dir = Path::new(env!(\"CARGO_MANIFEST_DIR\"));",
            "let (own, dir) = (std::env::var_os(\"CARGO_MANIFEST_DIR\"), PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")));",
            "let dir = std::env::var_os(\"FIXTURES\").unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into());",
            // The block runs when the variable is set, and the `match` is another statement.
            "match kind { A => a(), B => b() } if let Some(_) = std::env::var_os(\"CARGO_MANIFEST_DIR\") { read(env!(\"CARGO_MANIFEST_DIR\")) }",
            // The call after the fallback also runs when the variable is set.
            "let dir = std::env::var_os(\"CARGO_MANIFEST_DIR\").or_else(other).map(|_| PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")));",
        ] {
            assert_eq!(found(body), [3], "{body}");
        }
        for (method, fallback) in [("map_or", ""), ("map_or_else", "|| ")] {
            let body = format!(
                "let dir = env::var_os(\"CARGO_MANIFEST_DIR\").{method}(\n    {fallback}PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")),\n    |_| PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")),\n);"
            );
            assert_eq!(found(&body), [5], "{body}");
        }
        let helper = "fn corpus() -> PathBuf {\n    PathBuf::from(env!(\"CARGO_MANIFEST_DIR\"))\n}\n";
        assert_eq!(lines_in("crates/x/tests/support/corpus.rs", helper), [2]);
        assert_eq!(lines_in("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod checks {{\n{helper}}}\n")), [4]);
        let mut ctx = Ctx::default();
        ctx.module_cfgs.insert("crates/x/src/checks.rs".to_owned(), vec!["test".to_owned()]);
        let in_module = lint_file("crates/x/src/checks.rs", helper, &ctx);
        assert_eq!(in_module.iter().filter(|h| h.rule.id() == "build-folder").count(), 1);
    }

    #[test]
    fn a_folder_that_is_right_at_run_time_is_not_reported() {
        for body in [
            "let dir = vectorcraft_testkit::crate_dir(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../assets\");",
            "let dir = crate_dir(\n    env!(\"CARGO_MANIFEST_DIR\"),\n);",
            "let dir = std::env::var_os(\"CARGO_MANIFEST_DIR\").unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into());",
            "let own = std::env::var_os(\"CARGO_MANIFEST_DIR\");\nlet dir = own.unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into());",
            "let dir = env::var(\"CARGO_MANIFEST_DIR\").unwrap_or_else(|_| { env!(\"CARGO_MANIFEST_DIR\").to_owned() });",
            "let dir = std::env::var_os(\"CARGO_MANIFEST_DIR\")\n    .map_or_else(|| PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")), PathBuf::from);",
            "let dir = std::env::var_os(\"CARGO_MANIFEST_DIR\").map(PathBuf::from).unwrap_or(PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")));",
            "let dir = std::env::var_os(\"CARGO_MANIFEST_DIR\")\n    .map(|d| { PathBuf::from(d) })\n    .unwrap_or_else(|| PathBuf::from(env!(\"CARGO_MANIFEST_DIR\")));",
            "let dirs = (\n    env::var_os(\"CARGO_MANIFEST_DIR\").map(|d| { PathBuf::from(d) }),\n    env::var_os(\"CARGO_MANIFEST_DIR\").unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into()),\n);",
            "let dir = env::var(\"CARGO_MANIFEST_DIR\").map(|d| { let d = PathBuf::from(d); d.join(\"..\") }).unwrap_or_else(|_| env!(\"CARGO_MANIFEST_DIR\").into());",
            "let dir = env::var_os(\"CARGO_MANIFEST_DIR\").or_else(|| env::var_os(\"FIXTURES\")).unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into());",
            "let dir = match std::env::var_os(\"CARGO_MANIFEST_DIR\") { Some(dir) => dir, None => env!(\"CARGO_MANIFEST_DIR\").into() };",
            "let dir = env::var(\"CARGO_MANIFEST_DIR\").ok().map(PathBuf::from).unwrap_or_else(|| env!(\"CARGO_MANIFEST_DIR\").into());",
            "let dir = if let Some(dir) = std::env::var_os(\"CARGO_MANIFEST_DIR\") { dir } else { env!(\"CARGO_MANIFEST_DIR\").into() };",
            "let Some(dir) = std::env::var_os(\"CARGO_MANIFEST_DIR\") else { return env!(\"CARGO_MANIFEST_DIR\").into() };",
            "let text = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/lib.rs\"));",
            "let bytes = include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/a.png\"));",
            "let version = env!(\"CARGO_PKG_VERSION\");",
            "let text = \"env!(\\\"CARGO_MANIFEST_DIR\\\")\";",
            "// test-lint: allow build-folder the test compares the compiled text\nlet dir = env!(\"CARGO_MANIFEST_DIR\");",
        ] {
            assert_eq!(found(body), [0; 0], "{body}");
        }
        let read = "fn main() {\n    let dir = Path::new(env!(\"CARGO_MANIFEST_DIR\"));\n}\n";
        for path in ["crates/x/build.rs", "crates/x/examples/bench.rs", "crates/x/src/lib.rs"] {
            assert_eq!(lines_in(path, read), [0; 0], "{path}");
        }
    }
}
