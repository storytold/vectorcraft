//! The `never-fetched` rule: a test that skips when its files are missing, and no workflow fetches them.
//!
//! A conformance test reads a suite that is not in the repository. Without the suite it prints
//! `SKIPPED (no suite; run cargo xtask test262)` and passes. When no workflow runs that command, the test
//! passes on every run and checks nothing.
//!
//! The rule reads the `print!`, `println!`, `eprint!` and `eprintln!` of test code whose text names a
//! command of `cargo xtask`. It reports the message when no file in `.github/workflows` runs that command
//! with the flags that the message writes right after it, and the code passes over its checks there. It does
//! so when the block of the message goes on with a `return`, a `continue`, a `break` or a `None`, or when the
//! function prints the message instead of running a check. An assertion after the loop of a `continue` or a
//! `break` does not change this, because a count of failures is 0 without the files too. A message does not
//! count when the code after it in its block fails the test: an assertion, a `panic!` or an `Err` that leaves the
//! code. Such an `Err` is returned, is the value of the function or the closure, goes through a `?` or an `unwrap`,
//! or is in a local that the code uses later. An `Err` in a pattern, as in `if let Err(e) = tidy()`, only reads a
//! result, and one that the code drops, as in `let _ = Err(…)` or `Err(…).ok();`, fails nothing. An `unwrap` or an
//! `expect` after the `ok()` fails the test. The rule also leaves out a test that is ignored with a reason, because a
//! person or a command starts it.
//!
//! `cargo xtask test-lint` reads all tests and all workflows on every run ([`all`]), so a change that takes
//! the command out of a workflow is reported at the test that needs it. The commands in a shell function count
//! when the script calls the function. The rule does not read the commands that a script or `cargo xtask ci`
//! runs inside itself, a step in the form `{ run: … }` or a message that a constant holds. It takes each line
//! of a here-document for a command.

use std::collections::{HashSet, VecDeque};
use std::ops::ControlFlow;
use std::path::Path;

use super::command_params::{after, with_value_at};
use super::flow::{Callable, callables, called, closure_around, holder, is_declared, is_dropped, path_start, plain_let, receiver};
use super::unseeded_random::is_workflow;
use super::{
    File, Hit, MAX_FILE, Rule, allows, block_marks, calls_at, checks_itself, command_word, deeper_lines, enclosing_open, fold_block, git_search,
    ignored_with_reason, in_regions, is_allowed, is_assert_macro, is_helper_call, is_ident, is_scanned, literals_in, macro_args, macro_calls,
    matching, norm, open_quote, opens_closure_or_fn, parallel, quoted_scalar, read_small, runs_instead, shell_assignment, shell_code,
    shell_separators, shell_words, skip_ws, statement_start, unescape, words, workflow_code,
};

/// How a message names a command.
const XTASK: &str = "cargo xtask";

/// The macros that a test writes a message with.
const PRINTS: &[&str] = &["print", "println", "eprint", "eprintln"];

/// The options of a program that take the next word: the letters of the short ones, and the names of the long ones.
type Taking = (&'static str, &'static [&'static str]);

/// The programs that run the command in their arguments.
const RUNNERS: &[(&str, Taking)] = &[
    ("env", ("Cu", &["chdir", "unset"])),
    ("nice", ("n", &["adjustment"])),
    ("nohup", ("", &[])),
    ("sudo", ("CDRTUghprtu", &["chdir", "chroot", "close-from", "command-timeout", "group", "host", "other-user", "prompt", "role", "type", "user"])),
    ("timeout", ("ks", &["kill-after", "signal"])),
    ("xvfb-run", ("efnpsw", &["auth-file", "error-file", "server-args", "server-num", "wait", "xauth-protocol"])),
];

/// A command of `cargo xtask` with what comes after it: `["corpus", "--affinity"]`.
type Run = Vec<String>;

/// The messages in the tests of the repository that name a command which no workflow runs. `files` are the
/// files of the repository.
pub(super) fn all(root: &Path, files: &[String]) -> Result<Vec<Hit>, String> {
    let mut runs = vec![];
    for path in files.iter().filter(|path| is_workflow(path)) {
        let text = read_small(root, path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        runs.extend(runs_of(&text));
    }
    let list = git_search(root, &["grep", "--untracked", "-l", "-z", "-F", "-e", XTASK, "--", "*.rs"])?;
    let tests: Vec<&str> = list.split('\0').filter(|path| is_scanned(path)).collect();
    let found = parallel::map(&tests, |path| read_small(root, path).map_or(vec![], |src| hits(path, &src, &runs)));
    Ok(found.into_iter().flatten().collect())
}

/// The messages in the test code of `src` that name a command which is not in `runs`.
fn hits(path: &str, src: &str, runs: &[Run]) -> Vec<Hit> {
    let file = File::new(path, src);
    let m = &file.m;
    let exempt = allows(src, m);
    let all = callables(m);
    let mut hits = vec![];
    for call in macro_calls(m, 0, m.len()).into_iter().filter(|call| PRINTS.contains(&call.name.as_str())) {
        let Some((open, close)) = macro_args(m, call.at) else { continue };
        let texts = literals_in(file.src, m, open, close);
        let mut commands = texts.iter().flat_map(|text| named(&unescape(&String::from_utf8_lossy(text))));
        let missing = commands.find(|command| !runs.iter().any(|run| has(run, command)));
        let Some(missing) = missing.filter(|_| is_skip(&file, &all, call.at, close)) else { continue };
        let note = format!("skips without files, and no workflow runs `{XTASK} {}`", missing.join(" "));
        let mut hit = file.hit(call.at, Rule::NeverFetched, file.test_at(call.at), note);
        hit.last = file.lines.of(close);
        if !is_allowed(&exempt, hit.rule, hit.first, hit.last) {
            hits.push(hit);
        }
    }
    hits
}

/// Whether the message in `at..=close` is in test code and can be all that the code does about what is
/// missing.
fn is_skip(file: &File, all: &[Callable], at: usize, close: usize) -> bool {
    let m = &file.m;
    let by_hand = || file.tests.iter().any(|t| t.open <= at && at <= t.close && ignored_with_reason(file, t.attr, t.fn_at));
    // The message can be all of the arm of a `match`.
    let is_arm = m.get(skip_ws(m, close + 1)) == Some(&b',');
    let block = enclosing_open(m, at);
    let end = block.filter(|_| !is_arm).and_then(|open| matching(m, open)).unwrap_or(close);
    in_regions(&file.regions, at)
        && !checks_itself(m, close, end)
        && !gives_err(m, all, (at, close), end)
        && !by_hand()
        && skips_checks(file, all, at, close, end)
}

/// Methods that fail the test for an `Err` and for the `None` that `ok()` makes of it.
const FAILS: &[&[u8]] = &[b"expect", b"unwrap"];

/// Methods that give another value for an `Err` or a `None`.
const DROPS: &[&[u8]] = &[b"unwrap_or", b"unwrap_or_default", b"unwrap_or_else"];

/// Methods that give a `None` for a `None`. Another one, such as `or`, can give a value for it.
const KEEPS_NONE: &[&[u8]] = &[
    b"and",
    b"and_then",
    b"as_deref",
    b"as_deref_mut",
    b"as_mut",
    b"as_ref",
    b"cloned",
    b"copied",
    b"filter",
    b"flatten",
    b"inspect",
    b"map",
    b"take",
    b"zip",
];

/// Whether the code after the message in `at..=close` gives an `Err(…)` in its block, which ends at `end`, alone or in
/// another value, and the error leaves the code ([`leaves_code`]). One in another closure goes to what calls that
/// closure.
fn gives_err(m: &[u8], all: &[Callable], (at, close): (usize, usize), end: usize) -> bool {
    words(m, b"Err", close, end).into_iter().any(|err| {
        // The outermost brackets that hold it in its block: those of `Some(Err(e))`.
        let outer = std::iter::successors(enclosing_open(m, err), |&open| enclosing_open(m, open)).take_while(|&open| m[open] != b'{').last();
        let leaves = |from: usize, next: Option<usize>| next.is_some_and(|next| leaves_code(m, all, from, next));
        let in_outer = |open: usize| {
            let head = m[..open].trim_ascii_end();
            let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
            let from = if name < head.len() { receiver(m, name).0 } else { open };
            leaves(from, matching(m, open).map(|close| skip_ws(m, close + 1)))
        };
        let is_given = leaves(path_start(m, err), after(m, err)) || outer.is_some_and(in_outer);
        is_given && closure_around(m, all, err) == closure_around(m, all, at)
    })
}

/// Where the methods end that are called on the result before `next`, or whether its error fails the test or goes to
/// the caller there (`true`), or is dropped (`false`). `is_none` says that the value before `next` is the `None` that
/// `ok()` makes of an `Err`. The answer says it of the value after the methods.
fn after_methods(m: &[u8], mut next: usize, mut is_none: bool) -> ControlFlow<bool, (usize, bool)> {
    while m.get(next) == Some(&b'.') {
        let at = skip_ws(m, next + 1);
        let name = &m[at..at + m[at..].iter().take_while(|&&c| is_ident(c)).count()];
        if FAILS.contains(&name) {
            return ControlFlow::Break(true);
        }
        let Some(end) = after(m, at).filter(|_| !DROPS.contains(&name)) else { return ControlFlow::Break(false) };
        is_none = match name {
            b"ok" => true,
            b"ok_or" | b"ok_or_else" => false,
            _ if is_none && !KEEPS_NONE.contains(&name) => return ControlFlow::Break(false),
            _ => is_none,
        };
        next = end;
    }
    // A `?` after a `None` leaves without an error.
    if m.get(next) == Some(&b'?') { ControlFlow::Break(!is_none) } else { ControlFlow::Continue((next, is_none)) }
}

/// Whether the error of the expression from `from`, with the code after it from `next`, leaves the code around it: with
/// a `return`, a `break`, a `?` or an `unwrap`, as the value of the function or the closure, or in a local that the
/// code after it uses. The expression can be the value of an `if`, a `match` or a block. The `None` that `ok()` makes of
/// the error has to go through an `unwrap` or get an error again.
fn leaves_code(m: &[u8], all: &[Callable], mut from: usize, mut next: usize) -> bool {
    let mut is_none = false;
    loop {
        (next, is_none) = match after_methods(m, next, is_none) {
            ControlFlow::Break(given) => return given,
            ControlFlow::Continue(value) => value,
        };
        let head = m[..from].trim_ascii_end();
        let follows = |word: &[u8]| head.strip_suffix(word).is_some_and(|head| !head.last().copied().is_some_and(is_ident));
        // After a `|` it is the whole body of a closure.
        if follows(b"return") || follows(b"break") || head.ends_with(b"|") && matches!(m.get(next), Some(b')' | b',' | b';' | b'}')) {
            return !is_none;
        }
        if let Some(name) = local_of(m, from) {
            return m.get(next) == Some(&b';') && is_used(m, all, &name, next, is_none);
        }
        // The value of a `match` arm, or the last one of a block.
        let is_arm = head.ends_with(b"=>") && (matches!(m.get(next), Some(b',' | b'}')) || m[from] == b'{');
        let is_last = m.get(next) == Some(&b'}') && matches!(head.last(), Some(b'{' | b';' | b'}'));
        let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'{' && (is_arm || is_last)) else { return false };
        if opens_closure_or_fn(m, 0, open) || all.iter().any(|own| own.scope.is_none() && own.body.0 == open) {
            return !is_none;
        }
        let Some(around) = with_value_at(m, from) else { return false };
        (from, next) = around;
    }
}

/// The name of the local that gets the value at `from`: `_` too.
fn local_of(m: &[u8], from: usize) -> Option<String> {
    let start = skip_ws(m, statement_start(m, 0, from));
    if m[start..].starts_with(b"let ") {
        return plain_let(m, start).filter(|(_, value)| value.0 == from).map(|(name, _)| name);
    }
    let name = norm(m.get(start..from)?);
    name.strip_suffix('=').filter(|name| !name.is_empty() && name.bytes().all(is_ident)).map(str::to_owned)
}

/// Whether the function around `from` uses the local `name` after it, other than to drop it. A local with the `None` of
/// an error (`is_none`) counts only where a method fails the test for it or gives it an error again.
fn is_used(m: &[u8], all: &[Callable], name: &str, from: usize, is_none: bool) -> bool {
    let functions = all.iter().filter(|own| own.scope.is_none() && own.body.0 < from && from < own.body.1);
    let to = functions.map(|own| own.body.1).min().unwrap_or(m.len());
    let uses = |at: usize| {
        let end = at + name.len();
        match after_methods(m, skip_ws(m, end), is_none) {
            ControlFlow::Break(given) => given,
            ControlFlow::Continue((_, is_none)) => !is_none && !is_dropped(m, all, (at, end)) && local_of(m, at).as_deref() != Some("_"),
        }
    };
    name != "_" && words(m, name.as_bytes(), from, to).into_iter().any(uses)
}

/// Whether the code passes over checks where it prints the message in `at..=close`, whose block ends at `end`: the
/// block then leaves or gives `None`, or the function has a check that it runs instead of the message.
fn skips_checks(file: &File, all: &[Callable], at: usize, close: usize, end: usize) -> bool {
    let m = &file.m;
    let block = enclosing_open(m, at);
    // A `return` in another closure leaves only that closure.
    let around = closure_around(m, all, at);
    let is_exit = |exit: usize| enclosing_open(m, exit) == block && !m[..exit].ends_with(b"r#") && closure_around(m, all, exit) == around;
    let leaves = [b"return".as_slice(), b"continue", b"break", b"None"].into_iter().any(|word| words(m, word, close, end).into_iter().any(is_exit));
    if leaves {
        return true;
    }
    let Some(own) = holder(all, at) else { return false };
    let (body, end) = all[own].body;
    let helpers = HashSet::new();
    calls_at(m, body + 1, end).into_iter().any(|(check, name, method)| {
        holder(all, check) == Some(own)
            && !is_declared(m, check)
            && (name == "panic!"
                || name.strip_suffix('!').is_some_and(is_assert_macro)
                || is_helper_call(&name, method, &helpers)
                || !method
                    && !name.ends_with('!')
                    && called(file, all, &name, check).into_iter().any(|callee| {
                        let (from, to) = all[callee].body;
                        checks_itself(m, from, to)
                    }))
            && runs_instead(file, all, body, at, check, false)
    })
}

/// The commands that the text of a message names, each with the flags right after it.
fn named(text: &str) -> Vec<Run> {
    let command = |rest: &str| {
        let mut command = Run::new();
        for part in rest.split_whitespace() {
            let word = word(part);
            if word.is_empty() || word.starts_with('-') == command.is_empty() {
                break;
            }
            let is_whole = word.len() == part.len();
            command.push(word.to_owned());
            // `corpus)` and `corpus,` end the command.
            if !is_whole {
                break;
            }
        }
        command
    };
    text.match_indices(XTASK).map(|(at, _)| command(&text[at + XTASK.len()..])).filter(|command| !command.is_empty()).collect()
}

/// Whether `run` is the command of a message with all of its flags. `command` has the value after a `=` only up to the
/// first punctuation in it ([`word`]). A flag that ends with the `=` can have any value.
fn has(run: &[String], command: &[String]) -> bool {
    let is_flag = |own: &str, flag: &str| match flag.split_once('=') {
        None => own == flag,
        Some((_, "")) => own.starts_with(flag),
        Some(_) => word(own) == flag,
    };
    run.first() == command.first() && command.iter().skip(1).all(|flag| run.iter().any(|own| is_flag(own, flag)))
}

/// The scripts in the workflow `text`, as YAML reads them: the lines of a `run: >-` are one line, and those of a
/// `run: |` stay. They are the values of `run`, and of `command` and the keys that end in `-command`, with which a
/// workflow gives a command to an action or to another workflow. Every other value is left out with the lines
/// that it goes on in, such as a description that has a command in it. A key without a value, such as `steps:`, has
/// keys of its own in the lines under it. Only the value of `run:` can start there. The keys under `env` are
/// variables, so they are left out whatever their names are.
fn scripts(text: &str) -> Vec<String> {
    let (mut out, mut lines) = (vec![], text.lines().peekable());
    while let Some(line) = lines.next() {
        let code = workflow_code(line).trim_end();
        let start = code.trim_start().trim_start_matches("- ").trim_start();
        // `start` is a suffix of `code`, so this is the key's column.
        let key = code.len() - start.len();
        let Some((name, value)) = key_value(start) else { continue };
        // `steps: &steps` names the keys under it.
        if (value.is_empty() || value.starts_with('&')) && !matches!(name, "run" | "env") {
            continue;
        }
        let body = deeper_lines(&mut lines, key);
        if name != "run" && name != "command" && !name.ends_with("-command") {
            continue;
        }
        match block_marks(value, key) {
            Some((true, indent)) => out.push(fold_block(&body, indent)),
            Some((false, _)) => out.push(body.join("\n")),
            // A value without a mark can go on in the next lines too.
            None => {
                let joined = std::iter::once(value).chain(body).map(str::trim).collect::<Vec<_>>().join(" ");
                out.push(quoted_scalar(&joined).unwrap_or(joined));
            }
        }
    }
    out
}

/// The key and the value in a line of a YAML mapping. A key in quotes is given without them. `None` for a line that has
/// no key, such as a text in a list.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = match line.chars().next()? {
        quote @ ('\'' | '"') => line[1..].split_once(quote)?,
        _ => line.split_at(line.find(':')?),
    };
    let value = rest.trim_start().strip_prefix(':')?;
    (value.is_empty() || value.starts_with(char::is_whitespace)).then(|| (name.trim_end(), value.trim_start()))
}

/// The commands of `cargo xtask` that the workflow `text` runs.
fn runs_of(text: &str) -> Vec<Run> {
    scripts(text).into_iter().flat_map(|script| runs_in(&without_expressions(&script))).collect()
}

/// The shell script with workflow expressions replaced by spaces.
fn without_expressions(mut script: &str) -> String {
    let mut code = String::new();
    while let Some((before, rest)) = script.split_once("${{") {
        let Some((_, after)) = rest.split_once("}}") else { break };
        code.push_str(before);
        code.push(' ');
        script = after;
    }
    code.push_str(script);
    code
}

/// The `cargo xtask` commands that a script runs, also in `$(…)`, `eval`, a shell's `-c` argument and the functions that a
/// command calls.
fn runs_in(script: &str) -> Vec<Run> {
    let (mut runs, mut functions, mut scripts) = (vec![], vec![], VecDeque::from([script.to_owned()]));
    while let Some(script) = scripts.pop_front() {
        let (script, own) = without_functions(&shell_code(&script));
        functions.extend(own);
        let (code, inner) = without_substitutions(&script);
        scripts.extend(inner.into_iter().map(str::to_owned));
        let mut from = 0;
        for end in shell_separators(&code).iter().map(|separator| separator.end).chain([code.len()]) {
            let words = without_redirects(&shell_words(code[from..end].trim_end_matches(['|', '&', ';', '\n'])));
            from = end;
            if let Some(at) = program_at(&words, &|name| name == "cargo" || runs_scripts(name)) {
                let (program, args) = (name_of(words[at]), &words[at + 1..]);
                if program == "cargo" {
                    runs.extend(xtask_run(args));
                } else {
                    scripts.extend(script_argument(program, args));
                }
            }
            // A `)` after the name ends a `( … )` around the call.
            functions.retain(|(function, body)| {
                let is_called = program_at(&words, &|name| name.trim_end_matches(')') == function).is_some();
                if is_called {
                    scripts.push_back(body.clone());
                }
                !is_called
            });
        }
    }
    runs
}

/// The shell code without the functions that it defines, and the name and the body of each one. The functions in a body
/// stay in it.
fn without_functions(script: &str) -> (String, Vec<(String, String)>) {
    let mut at = 0;
    let place = |word: &str| {
        // Only spaces come before the next word.
        let start = at + script[at..].find(word).unwrap_or_default();
        at = start + word.len();
        (start, at)
    };
    let words: Vec<(usize, usize)> = shell_words(script).into_iter().map(place).collect();
    let (mut code, mut functions, mut from) = (String::new(), vec![], 0);
    for &(start, _) in &words {
        if start >= from
            && let Some((name, body, end)) = function_at(script, &words, start)
        {
            code.push_str(&script[from..start]);
            functions.push((name.to_owned(), body.to_owned()));
            from = end;
        }
    }
    code.push_str(&script[from..]);
    (code, functions)
}

/// The name and the body of the function that the shell code defines at `at`, and where the definition ends. `words` has the
/// start and the end of each word of the code.
fn function_at<'a>(script: &'a str, words: &[(usize, usize)], at: usize) -> Option<(&'a str, &'a str, usize)> {
    let head = script[at..].strip_prefix("function ");
    let named = head.unwrap_or(&script[at..]).trim_start();
    let name = &named[..named.find(|c: char| !is_word(c)).unwrap_or(named.len())];
    let after = named[name.len()..].trim_start();
    let body = match after.strip_prefix('(').and_then(|list| list.trim_start().strip_prefix(')')) {
        Some(body) => body.trim_start(),
        // `function fetch {` has no `()`.
        None => head.and(Some(after))?,
    };
    let open = script.len() - body.len();
    let close = match body.strip_prefix(['{', '('])? {
        group if body.starts_with('(') => open + 1 + closing(group)?,
        group if group.starts_with(char::is_whitespace) => group_close(script, words, open)?,
        _ => return None,
    };
    (!name.is_empty()).then_some((name, &script[open + 1..close], close + 1))
}

/// The `}` of the `{ … }` group that opens at `open`.
fn group_close(script: &str, words: &[(usize, usize)], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    for &(start, end) in words.iter().filter(|&&(start, _)| start > open) {
        let word = &script[start..end];
        if word == "{" || word.ends_with("){") {
            depth += 1;
        } else if word.starts_with('}') {
            depth -= 1;
        }
        if depth == 0 {
            return Some(start);
        }
    }
    None
}

/// Where the program that a command runs is among its words, when `is_program` takes its name. A keyword, an assignment, a
/// variable, an option and a program of [`RUNNERS`] with what it gets can come before it. Every other program only gets
/// the words after it as arguments.
fn program_at(words: &[&str], is_program: &dyn Fn(&str) -> bool) -> Option<usize> {
    let (mut at, mut takes) = (0, None);
    while let Some(&word) = words.get(at) {
        let name = name_of(word);
        if is_program(name) {
            return Some(at);
        }
        let runner = RUNNERS.iter().find(|(runner, _)| *runner == name);
        takes = runner.map(|&(_, taking)| taking).or(takes);
        // What a runner can get before the command: a duration, or an assignment in quotes.
        let is_given = takes.is_some() && (word.starts_with(|c: char| c.is_ascii_digit()) || shell_assignment(word.trim_start_matches(['"', '\''])));
        at += if word.starts_with('-') {
            1 + usize::from(takes.is_some_and(|taking| takes_next(word, taking)))
        } else if runner.is_some() || is_given || name.starts_with('$') || command_word(word).is_none() {
            1
        } else {
            // The commands of a `case` start after a label.
            words[at..].iter().position(|word| word.ends_with(')'))? + 1
        };
    }
    None
}

/// Whether the option `word` takes the next word as its value. `-u`, `-Eu` and `--user` of `sudo` do. `-uroot` and
/// `--user=root` have theirs already.
fn takes_next(word: &str, (letters, names): Taking) -> bool {
    match word.strip_prefix("--") {
        Some(name) => names.contains(&name),
        None => word.find(|c: char| letters.contains(c)).is_some_and(|at| at + 1 == word.len()),
    }
}

/// The arguments of a command without its redirections and their targets.
fn without_redirects<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mut target = false;
    let mut args = Vec::new();
    for &word in words {
        if std::mem::take(&mut target) {
            continue;
        }
        let redirect = word
            .match_indices(['<', '>'])
            .find(|&(at, _)| open_quote(word, at).is_none() && word[..at].bytes().rev().take_while(|&c| c == b'\\').count().is_multiple_of(2));
        if let Some((at, _)) = redirect {
            let (arg, op) = word.split_at(at);
            if !arg.bytes().all(|c| c.is_ascii_digit()) {
                args.push(arg);
            }
            target = op.trim_start_matches(['<', '>', '&', '|']).is_empty();
        } else {
            args.push(word);
        }
    }
    args
}

/// The script with each active `$(…)` replaced by a placeholder, and the code inside each one.
fn without_substitutions(script: &str) -> (String, Vec<&str>) {
    let (mut code, mut inner, mut from) = (String::new(), vec![], 0);
    for (at, mark) in script.match_indices("$(") {
        if at < from {
            continue;
        }
        code.push_str(&script[from..at]);
        from = at;
        let quoted = open_quote(&code, code.len()).is_some_and(|quote| code.as_bytes()[quote] == b'\'');
        let backslashes = code.bytes().rev().take_while(|&c| c == b'\\').count();
        if quoted || !backslashes.is_multiple_of(2) {
            continue;
        }
        let start = at + mark.len();
        let Some(end) = closing(&script[start..]) else { continue };
        let body = &script[start..start + end];
        // `$((…))` is arithmetic.
        if !body.starts_with('(') {
            inner.push(body);
        }
        code.push('$');
        from = start + end + 1;
    }
    code.push_str(&script[from..]);
    (code, inner)
}

/// The closing `)` in the code after a `$(`. Nested substitutions start with their own quoting.
fn closing(code: &str) -> Option<usize> {
    let (mut depth, mut quote, mut escaped) = (0usize, None, false);
    let mut outer = Vec::new();
    let mut chars = code.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if quote != Some('\'') => escaped = true,
            '$' if quote != Some('\'') && chars.peek().is_some_and(|&(_, next)| next == '(') => {
                chars.next();
                outer.push((depth, quote));
                (depth, quote) = (0, None);
            }
            c if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => {
                let Some(previous) = outer.pop() else { return Some(at) };
                (depth, quote) = previous;
            }
            _ => {}
        }
    }
    None
}

/// The command and flags of a `cargo xtask` or `cargo run -p xtask` invocation.
fn xtask_run(words: &[&str]) -> Option<Run> {
    // `+stable` names a toolchain.
    let start = words.iter().position(|word| !word.starts_with(['+', '-']))?;
    let (first, rest) = words[start..].split_first()?;
    let own = match *first {
        "xtask" => rest,
        "run" => {
            let end = rest.iter().position(|word| *word == "--");
            let options = &rest[..end.unwrap_or(rest.len())];
            let package = options
                .iter()
                .position(|word| matches!(*word, "--package=xtask" | "--bin=xtask"))
                .or_else(|| options.windows(2).position(|pair| matches!(pair, ["-p" | "--package" | "--bin", "xtask"])).map(|at| at + 1))?;
            // Cargo options end at `--` when it is present.
            &rest[end.unwrap_or(package) + 1..]
        }
        _ => return None,
    };
    // The last argument in a subshell ends with its `)`.
    let run: Run = own.iter().map(|part| unquoted(part.trim_end_matches(')'))).filter(|part| !matches!(part.as_str(), "" | "--")).collect();
    (!run.is_empty()).then_some(run)
}

/// Whether the program can run a script that it gets as an argument ([`script_argument`]).
fn runs_scripts(program: &str) -> bool {
    matches!(program, "eval" | "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "fish")
}

/// The script in the arguments `words`: the one that a shell gets with `-c`, or the words that `eval` runs together.
fn script_argument(program: &str, words: &[&str]) -> Option<String> {
    if program == "eval" {
        return Some(words.iter().map(|word| unquoted(word)).collect::<Vec<_>>().join(" "));
    }
    shell_script(words).map(unquoted)
}

/// The script that a shell gets with `-c`: the first argument that is no option.
fn shell_script<'a>(words: &[&'a str]) -> Option<&'a str> {
    let (mut is_script, mut is_value) = (false, false);
    for &word in words {
        if std::mem::take(&mut is_value) {
            continue;
        }
        if !word.starts_with(['-', '+']) {
            return is_script.then_some(word);
        }
        let letters = if word.starts_with("--") { "" } else { word };
        is_script |= letters.contains('c');
        // The `o` of `-euo pipefail` takes the next word, as `--rcfile` does.
        is_value = letters.contains(['o', 'O']) || matches!(word, "--rcfile" | "--init-file");
    }
    None
}

/// The text that a program gets for a shell word: without its quotes, and without the `\` before a character.
fn unquoted(word: &str) -> String {
    let (mut out, mut quote) = (String::new(), None);
    let mut chars = word.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            _ if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            // Between two `"`, a `\` before any other character is text.
            '\\' if quote.is_none() || quote == Some('"') && chars.peek().is_some_and(|next| matches!(next, '"' | '\\' | '$' | '`')) => {
                out.extend(chars.next());
            }
            _ => out.push(c),
        }
    }
    out
}

/// The program in a shell word, including a path such as `"$HOME/.cargo/bin/cargo"`.
fn name_of(word: &str) -> &str {
    let word = word.trim_start_matches('(').trim_matches(['"', '\'']);
    if word.contains(char::is_whitespace) { "" } else { word.rsplit('/').next().unwrap_or_default() }
}

/// The command or the flag that `part` starts with, with the value after a `=`: `--suite=affinity` in
/// `--suite=affinity)`. A value that the code fills in (`--suite={suite}`) is left out.
fn word(part: &str) -> &str {
    &part[..part.find(|c: char| !is_word(c) && c != '=').unwrap_or(part.len())]
}

/// Whether the name of a command or a flag can have the letter.
fn is_word(c: char) -> bool {
    c == '-' || u8::try_from(c).is_ok_and(is_ident)
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git, touches};
    use super::{Run, all, hits, runs_of};

    /// The commands that the workflow `text` runs.
    fn ran(text: &str) -> Vec<String> {
        runs_of(text).iter().map(|run| run.join(" ")).collect()
    }

    #[test]
    fn the_commands_that_a_workflow_runs_are_read() {
        for text in [
            "      - run: cargo xtask corpus --affinity",
            "      - \"run\": cargo xtask corpus --affinity",
            "        'run' : |\n          cargo xtask corpus --affinity\n",
            "          command: cargo xtask corpus --affinity",
            "          command: 'cargo xtask corpus --affinity'",
            "      lint-command: cargo xtask corpus --affinity",
            "        run:\n          cargo xtask corpus\n          --affinity\n",
            "    steps: &steps\n      - run: cargo xtask corpus --affinity\n",
            "      - env:\n          SUITE: all\n        run: cargo xtask corpus --affinity",
            "        run: cargo xtask 'corpus' --\"affinity\"",
            "        run: \"cargo xtask corpus --affinity\"",
            r#"        run: "set -e\ncargo xtask corpus --affinity""#,
            "        run: 'cargo xtask corpus\n          --affinity'",
            "        run: bash -euxc 'cargo xtask corpus --affinity'",
            "        run: bash -c 'echo start; cargo xtask corpus --affinity'",
            "        run: eval 'cargo xtask corpus --affinity'",
            "        run: echo \"$(cargo xtask corpus --affinity)\"",
            "        run: timeout 30m cargo xtask corpus --affinity",
            "        run: timeout 30m /bin/bash -o pipefail -c 'cargo xtask corpus --affinity'",
            "        run: bash --noprofile -euo pipefail -c 'cargo xtask corpus --affinity'",
            "        run: env SUITE=all nice cargo xtask corpus --affinity",
            "        run: env \"RUSTFLAGS=-C debuginfo=0\" cargo xtask corpus --affinity",
            "        run: timeout -s KILL \"$LIMIT\" cargo xtask corpus --affinity",
            "        run: sudo -E cargo xtask corpus --affinity",
            "        run: sudo -u runner cargo xtask corpus --affinity",
            "        run: sudo -urunner cargo xtask corpus --affinity",
            "        run: sudo --user runner --preserve-env cargo xtask corpus --affinity",
            "        run: timeout --signal TERM 30s cargo xtask corpus --affinity",
            "        run: timeout --signal=TERM --kill-after 10s 30m cargo xtask corpus --affinity",
            "        run: xvfb-run --server-args \"-screen 0 640x480x24\" cargo xtask corpus --affinity",
            "        run: time -p cargo xtask corpus --affinity",
            "        run: if ! cargo xtask corpus --affinity; then exit 1; fi",
            "        run: |\n          fetch() { cargo xtask corpus --affinity; }\n          fetch\n",
            "        run: fetch(){ cargo xtask corpus --affinity; }; fetch",
            "        run: |\n          function fetch {\n            if $ALL; then { cargo xtask corpus --affinity; } fi\n          }\n          \
                if ! fetch; then exit 1; fi\n",
            "        run: |\n          fetch() ( cargo xtask corpus --affinity )\n          list=$(fetch)\n",
            "        run: |\n          all()\n          {\n            fetch\n          }\n          fetch() {\n            \
                cargo xtask corpus --affinity\n          }\n          SUITE=all all\n",
            "        run: case $SUITE in affinity) cargo xtask corpus --affinity ;; esac",
            "        run: |\n          case $SUITE in\n            affinity) cargo xtask corpus --affinity ;;\n          esac\n",
            "        run: |\n          set -e\n          cargo xtask corpus --affinity\n          cargo test -p affinity",
            "        run: |\n          cargo xtask corpus \\\n            --affinity\n",
            // YAML makes one line of these.
            "      - run: >-\n          cargo xtask corpus\n          --affinity\n",
            "        with:\n          command: >\n            CARGO_TERM_COLOR=never\n            cargo xtask corpus\n            \
                --affinity\n          targets: \"\"\n",
            "        run: cargo xtask corpus\n          --affinity\n",
            "        run: cargo xtask corpus --affinity # the files of the tests",
            "        run: cargo build && CARGO_TERM_COLOR=never cargo xtask corpus --affinity && cargo test",
            "        run: cargo run --quiet --locked -p xtask -- corpus --affinity",
            "        run: cargo run --package=xtask --release -- corpus --affinity",
            "        run: cargo run -p xtask corpus --affinity",
            "        run: cargo +stable --quiet xtask corpus --affinity",
            "        run: list=$(cargo xtask corpus --affinity)",
            "        run: echo start; cargo xtask corpus --affinity",
            "        run: (cd corpus && cargo xtask corpus --affinity)",
            "        run: |\n          \"$HOME/.cargo/bin/cargo\" xtask corpus --affinity",
        ] {
            assert_eq!(ran(text), ["corpus --affinity"], "{text}");
        }
        for text in [
            "run: cargo xtask corpus | grep -- --affinity",
            "run: bash -c 'cargo xtask corpus' --affinity",
            "run: bash -c 'cargo xtask corpus; echo --affinity'",
            "run: echo \"$(cargo xtask corpus)\" --affinity",
            "run: cargo xtask corpus 2> --affinity",
        ] {
            assert_eq!(ran(text), ["corpus"], "{text}");
        }
        let group = "command: ${{ github.event_name != 'pull_request' && 'NEXTEST_PROFILE=all-failures ' || '' }}cargo xtask ci group x tests";
        assert_eq!(ran(group), ["ci group x tests"]);
        let release = "run: if ! version=$(cargo run --quiet --locked -p xtask -- version release \
                       \"$RUNNER_TEMP/releases\" 2> \"$RUNNER_TEMP/error\"); then";
        let runs = runs_of(release);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].get(..2), Some(["version".to_owned(), "release".to_owned()].as_slice()));
        assert_eq!(ran("  - run: cargo xtask test262\n  - run: cargo xtask version check \"$FOLDER\"\n"), ["test262", "version check $FOLDER"]);
        let blank =
            "  - run: >\n      cargo xtask test262\n\n      cargo xtask corpus\n  - run: |\n      cargo xtask corpus\n      echo --affinity\n";
        assert_eq!(ran(blank), ["test262", "corpus", "corpus"], "a blank line and the lines of a `|` block keep the commands apart");
    }

    #[test]
    fn a_workflow_line_that_runs_no_command_gives_none() {
        for text in [
            "",
            "      # run: cargo xtask test262",
            "      - name: Run cargo xtask test262",
            "    description: The command that fetches the files, such as cargo xtask test262",
            "      - name: >-\n          Run\n          cargo xtask test262\n",
            "    description: |\n      The suite comes from\n      cargo xtask test262\n",
            "        env:\n          FETCH_HINT: cargo xtask test262",
            "        env:\n          FETCH_HINT: |\n            cargo xtask test262\n",
            "        env:\n          FETCH_HINT: >-\n            cargo xtask\n            test262\n",
            "        env:\n          FETCH_HINT: cargo xtask\n            test262\n",
            "        env:\n          FETCH_COMMAND: cargo xtask test262",
            "        env:\n          \"FETCH_HINT\": |\n            run: cargo xtask test262\n",
            "        env:\n          run: cargo xtask test262",
            "    env: &env\n      SUITE: all\n\n      fetch-command: cargo xtask test262\n",
            "      - \"run: cargo xtask test262\"",
            "      command:\n        description: What fetches the files, such as cargo xtask test262\n        required: true\n",
            "        run: echo \"::error::run cargo xtask test262 first\"",
            "        run: printf 'cargo xtask test262\\n'",
            "        run: env LC_ALL=C printf '%s\\n' cargo xtask test262",
            "        run: timeout 5 echo cargo xtask test262",
            "        run: sudo -E echo cargo xtask test262",
            "        run: git ls-files -- cargo xtask test262",
            "        run: timeout 5 git ls-files -- cargo xtask test262",
            "        run: grep 'cargo xtask test262' README.md",
            "        run: gh issue comment 1 --body \"run cargo xtask test262\"",
            "        run: |\n          gh issue comment 1 --body \"Please\n          run cargo xtask test262\"",
            "        run: note=\"run cargo xtask test262\"",
            "        run: bash -c 'echo cargo xtask test262'",
            "        run: grep -c 'cargo xtask test262' README.md",
            "        run: echo '$(cargo xtask test262)'",
            "        run: echo \"$(pwd) cargo xtask test262\"",
            "      - \"xtask/src/test262.rs\"",
            "        run: cargo build --locked -p xtask",
            "        run: cargo run --locked -p xtask",
            "        run: cargo test -p xtask -- test262",
            "        run: cargo run -p fetch -- xtask test262",
            "        run: cargo test -p js --test test262",
            "        run: timeout --signal cargo xtask test262",
            // Nothing calls these functions.
            "        run: |\n          fetch() { cargo xtask test262; }\n          cargo build\n",
            "        run: |\n          fetch() {\n            cargo xtask test262\n          }\n          git fetch\n",
            "        run: |\n          fetch() { cargo xtask test262; }\n          function all { fetch; }\n",
        ] {
            assert_eq!(ran(text), [""; 0], "{text}");
        }
    }

    /// The commands that the test code `src` of the file `path` names while workflows run only `runs`.
    fn missing(path: &str, src: &str, runs: &[&str]) -> Vec<String> {
        let runs: Vec<Run> = runs.iter().map(|run| run.split(' ').map(str::to_owned).collect()).collect();
        let named = |note: &str| note.split('`').nth(1).unwrap().to_owned();
        hits(path, src, &runs).iter().map(|hit| named(&hit.note)).collect()
    }

    /// [`missing`] for a test with the body `body`.
    fn in_test(body: &str, runs: &[&str]) -> Vec<String> {
        missing("crates/js/tests/test262.rs", &format!("#[test]\nfn suite() {{\n{body}\n}}\n"), runs)
    }

    const SKIP: &str = "let Some(root) = suite_root() else {\n    println!(\"SKIPPED (no suite; run cargo xtask test262)\");\n    return;\n};\n\
        assert_eq!(failures(&root), [\"\"; 0]);";

    /// A body that runs `code` between its message and its `return`.
    fn before_return(code: &str) -> String {
        format!(
            "let Some(root) = suite_root() else {{\n    println!(\"run cargo xtask test262\");\n    {code}\n    return;\n}};\n\
             assert_eq!(failures(&root), 0);"
        )
    }

    #[test]
    fn a_skip_without_a_workflow_that_fetches_the_files_is_reported() {
        for body in [
            SKIP,
            "let Ok(root) = suite_root() else {\n    eprintln!(\"no suite: `cargo xtask test262` fetches it\");\n    return Ok(());\n};\n\
                assert!(root.exists());",
            "for folder in folders() {\n    if !folder.exists() {\n        \
                println!(\"run cargo xtask test262, then {folder:?} is there\");\n        continue;\n    }\n    \
             assert_eq!(failures(&folder), 0);\n}",
            "match suite_root() {\n    Some(root) => assert_eq!(failures(&root), 0),\n    None => println!(\"run cargo xtask test262\"),\n}",
            "if let Some(root) = suite_root() {\n    assert_eq!(failures(&root), 0);\n} else {\n    \
                print!(\"no suite; run \\\n        cargo xtask test262\\n\");\n}",
            "let root = suite_root().or_else(|| {\n    eprint!(\"run cargo xtask test262\\n\");\n    None\n});\n\
                assert!(root.is_none_or(|root| passes(&root)));",
            "if let Some(root) = suite_root() {\n    assert_eq!(failures(&root), 0);\n    return;\n}\nprintln!(\"run cargo xtask test262\");",
            "if root.exists() {\n    check_suite(&root);\n} else {\n    println!(\"run cargo xtask test262\");\n}",
            "fn read_suite(root: &Path) { assert_eq!(failures(root), 0); }\n\
             if root.exists() {\n    read_suite(&root);\n} else {\n    println!(\"run cargo xtask test262\");\n}",
            "for root in roots() {\n    if root.exists() {\n        assert_eq!(failures(&root), 0);\n    } else {\n        \
             println!(\"run cargo xtask test262\");\n    }\n}",
            "for root in roots() {\n    if root.exists() {\n        assert_eq!(failures(&root), 0);\n        continue;\n    }\n    \
             println!(\"run cargo xtask test262\");\n}",
            "for root in roots() {\n    if root.exists() {\n        assert_eq!(failures(&root), 0);\n        break;\n    }\n    \
             println!(\"run cargo xtask test262\");\n}",
            "'roots: for root in roots() {\n    for folder in folders(&root) {\n        if folder.exists() {\n            \
             assert_eq!(failures(&folder), 0);\n            continue 'roots;\n        }\n    }\n    \
             println!(\"run cargo xtask test262\");\n}",
            // An `Err` that the code only reads, or that another closure gives.
            "let Some(root) = suite_root() else {\n    println!(\"run cargo xtask test262\");\n    \
             if let Err(e) = tidy() {\n        eprintln!(\"{e}\");\n    }\n    return;\n};\nassert_eq!(failures(&root), 0);",
            "let Some(root) = suite_root() else {\n    println!(\"run cargo xtask test262\");\n    match (tidy(), clean()) {\n        \
             (Ok(()), Ok(())) => {}\n        (Err(e), _) | (_, Err(e)) => eprintln!(\"{e}\"),\n    }\n    return;\n};\n\
             assert_eq!(failures(&root), 0);",
            "let Some(root) = suite_root() else {\n    println!(\"run cargo xtask test262\");\n    \
             tidy().or_else(|e| if e.is_empty() { Ok(()) } else { Err(e) }).ok();\n    return;\n};\nassert_eq!(failures(&root), 0);",
            // The count is 0 without the files too.
            "let mut failed = 0;\nfor root in roots() {\n    if !root.exists() {\n        println!(\"run cargo xtask test262\");\n        \
             break;\n    }\n    failed += failures(&root);\n}\nassert_eq!(failed, 0);",
            "let mut failed = 0;\nfor root in roots() {\n    if !root.exists() {\n        println!(\"run cargo xtask test262\");\n        \
             continue;\n    }\n    failed += failures(&root);\n}\nassert_eq!(failed, 0);",
        ] {
            assert_eq!(in_test(body, &["ci checks", "test26", "corpus --affinity test262"]), ["cargo xtask test262"], "{body}");
            assert_eq!(in_test(body, &["ci checks", "test262"]), [""; 0], "{body}");
        }
        // The code builds an `Err` and drops it.
        for dropped in [
            "let _ = Err::<(), _>(\"no suite\");",
            "Err::<(), _>(\"no suite\").ok();",
            "drop(Err::<(), _>(\"no suite\"));",
            "let _ = Some(Err::<(), _>(\"no suite\"));",
            "let _ = if strict() { Err(\"no suite\") } else { Ok(()) };",
            "let missing = Err::<(), _>(\"no suite\");\n    missing.ok();",
            "let missing = Err::<(), _>(\"no suite\");\n    let _ = missing;",
            "let missing = Err::<(), _>(\"no suite\").ok();\n    println!(\"{}\", missing.is_none());",
            "Err::<(), _>(\"no suite\").ok()?;",
            "Err::<(), _>(\"no suite\").ok().unwrap_or_default();",
            "Err::<(), _>(\"no suite\").ok().or(Some(())).unwrap();",
            "let missing = Err::<(), _>(\"no suite\").ok();\n    missing.or(Some(())).unwrap();",
        ] {
            assert_eq!(in_test(&before_return(dropped), &[]), ["cargo xtask test262"], "{dropped}");
        }
        // The error, or the `None` that `ok()` makes of it, fails the test.
        for failing in [
            "Err::<(), _>(\"no suite\").unwrap();",
            "Err::<(), _>(\"no suite\").ok().unwrap();",
            "Err::<(), _>(\"no suite\").ok().expect(\"a suite\");",
            "Err::<(), _>(\"no suite\").ok().map(|()| 1).unwrap();",
            "Err::<(), _>(\"no suite\").ok().as_mut().unwrap();",
            "Err::<(), _>(\"no suite\").ok().zip(Some(1)).unwrap();",
            "Err::<(), _>(\"no suite\").ok().ok_or(\"no suite\")?;",
            "if strict() { Err(\"no suite\") } else { Ok(()) }.ok().unwrap();",
            "let missing = Err::<(), _>(\"no suite\");\n    missing.ok().unwrap();",
            "let missing = Err::<(), _>(\"no suite\");\n    let _ = missing.ok().unwrap();",
            "let missing = Err::<(), _>(\"no suite\").ok();\n    missing.unwrap();",
        ] {
            assert_eq!(in_test(&before_return(failing), &[]), [""; 0], "{failing}");
        }
        let bare = format!("#[test]\n#[ignore]\nfn suite() {{\n{SKIP}\n}}\n");
        assert_eq!(missing("crates/js/tests/test262.rs", &bare, &[]), ["cargo xtask test262"], "ignored without a reason");
    }

    #[test]
    fn a_workflow_has_to_run_the_command_with_the_flags_of_the_message() {
        let helper = "pub fn corpus() -> Option<PathBuf> {\n    let root = folder();\n    if root.exists() {\n        return Some(root);\n    }\n    \
            eprintln!(\"no corpus: run `cargo xtask corpus --affinity` (or cargo xtask corpus)\");\n    None\n}\n";
        let of = |runs: &[&str]| missing("crates/affinity/tests/support/corpus.rs", helper, runs);
        assert_eq!(of(&["corpus --affinity"]), [""; 0]);
        assert_eq!(of(&["corpus --locked --affinity"]), [""; 0]);
        assert_eq!(of(&["corpus", "corpus --scripts"]), ["cargo xtask corpus --affinity"]);
        assert_eq!(of(&[]), ["cargo xtask corpus --affinity"], "one hit for a message that names two commands");

        let exact = helper.replace("--affinity", "--suite=affinity");
        let any = helper.replace("--affinity", "--suite={suite}");
        let notes = |src: &str, workflow: &str| {
            hits("crates/affinity/tests/support/corpus.rs", src, &runs_of(workflow)).into_iter().map(|hit| hit.note).collect::<Vec<_>>()
        };
        let matched = "run: cargo xtask corpus --suite=affinity";
        for workflow in [matched, "run: cargo xtask corpus --suite=\"affinity\""] {
            assert_eq!(notes(&exact, workflow), [""; 0], "{workflow}");
        }
        for workflow in ["run: cargo xtask corpus --suite=other", "run: cargo xtask corpus"] {
            assert_eq!(notes(&exact, workflow), ["skips without files, and no workflow runs `cargo xtask corpus --suite=affinity`"]);
        }
        assert_eq!(notes(&any, matched), [""; 0]);
        let folder = helper.replace("--affinity", "--suite=affinity/all");
        assert_eq!(notes(&folder, "run: cargo xtask corpus --suite=affinity/all"), [""; 0], "a value with punctuation");
        let longer = notes(helper, "run: cargo xtask corpus --affinity.bak");
        assert_eq!(longer, ["skips without files, and no workflow runs `cargo xtask corpus --affinity`"], "another flag");
    }

    #[test]
    fn a_message_that_is_no_silent_skip_is_not_reported() {
        for body in [
            "let command = \"cargo xtask test262\";\nrun(command);",
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    assert!(!required);\n    return;\n}",
            "eprintln!(\"run cargo xtask test262\");\nassert!(root.exists());",
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    return Err(\"no suite\".into());\n}",
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    if required {\n        return Err(\"no suite\".into());\n    }\n    \
             return Ok(());\n}",
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    return Some(Err(\"no suite\"));\n}",
            // The error leaves the code in another way than with a `return`.
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    Err(\"no suite\")\n} else {\n    assert_eq!(failures(&root), 0);\n    \
             Ok(())\n}",
            "match suite_root() {\n    Some(root) => {\n        assert_eq!(failures(&root), 0);\n        Ok(())\n    }\n    None => {\n        \
             eprintln!(\"run cargo xtask test262\");\n        Result::Err(\"no suite\")\n    }\n}",
            "let root = match suite_root() {\n    Some(root) => root,\n    None => {\n        eprintln!(\"run cargo xtask test262\");\n        \
             Err(\"no suite\")?;\n        return Ok(());\n    }\n};\nassert_eq!(failures(&root), 0);",
            "let root = if root.exists() {\n    assert_eq!(failures(&root), 0);\n    Ok(root)\n} else {\n    \
             eprintln!(\"run cargo xtask test262\");\n    Err(\"no suite\")\n}\n.unwrap();",
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    let missing = Err(\"no suite\");\n    return missing;\n}",
            // The `return` leaves only the closure.
            "if !root.exists() {\n    eprintln!(\"run cargo xtask test262\");\n    let _done = || return;\n}\nassert!(root.exists());",
            "assert!(root.exists());\nprintln!(\"to write the table, run cargo xtask tables\");",
            "if failures > 0 {\n    eprintln!(\"run cargo xtask test262\");\n}\nassert_eq!(failures, 0);",
            "println!(\"run cargo xtask test262\");\nfor root in roots() {\n    if !root.exists() { continue; }\n    read_suite(&root);\n}",
            // The message comes after the check too.
            "for root in roots() {\n    if root.exists() {\n        assert_eq!(failures(&root), 0);\n        break;\n    }\n}\n\
             println!(\"run cargo xtask test262\");",
            "for root in roots() {\n    for folder in folders(&root) {\n        if folder.exists() {\n            \
             assert_eq!(failures(&folder), 0);\n            continue;\n        }\n        missing += 1;\n    }\n    \
             println!(\"run cargo xtask test262\");\n}",
            "roots().for_each(|root| {\n    if root.exists() {\n        assert_eq!(failures(&root), 0);\n        return;\n    }\n});\n\
             println!(\"run cargo xtask test262\");",
        ] {
            assert_eq!(in_test(body, &[]), [""; 0], "{body}");
        }
        for message in ["SKIPPED (no suite)", "SKIPPED (no suite; see cargo xtask --help)", "SKIPPED (no suite; see the commands of cargo xtask)"] {
            let body = format!("let Some(root) = suite_root() else {{\n    println!(\"{message}\");\n    return;\n}};");
            assert_eq!(in_test(&body, &[]), [""; 0], "{body}");
        }
        let allowed = "let Some(root) = suite_root() else {\n    \
                       // test-lint: allow never-fetched the files of this suite are not public\n    \
                       println!(\"SKIPPED (run cargo xtask test262)\");\n    return;\n};";
        assert_eq!(in_test(allowed, &[]), [""; 0], "{allowed}");
        let file = "crates/js/tests/test262.rs";
        let by_hand = format!("#[test]\n#[ignore = \"a person starts it\"]\nfn suite() {{\n{SKIP}\n}}\n");
        assert_eq!(missing(file, &by_hand, &[]), [""; 0], "ignored with a reason");
        let shipped = format!("pub fn suite() {{\n{SKIP}\n}}\n");
        assert_eq!(missing("crates/js/src/lib.rs", &shipped, &[]), [""; 0], "no test code");
        assert_eq!(missing(file, &shipped, &[]), ["cargo xtask test262"], "the same function in a test file");
    }

    #[test]
    fn a_command_that_leaves_the_workflows_is_reported_at_the_test() {
        let repo = tempfile::Builder::new().prefix("test-lint-never-fetched-").tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "--quiet"]).unwrap();
        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        };
        let found = || all(root, &crate::repo_files(root).unwrap()).unwrap();
        let (test, workflow) = ("crates/js/tests/test262.rs", ".github/workflows/js.yaml");
        write(test, &format!("#[test]\nfn suite() {{\n{SKIP}\n}}\n"));
        write("docs/development.md", "The suite comes with `cargo xtask test262`.\n");
        write(workflow, "jobs:\n  js:\n    steps:\n      - run: cargo xtask test262\n      - run: cargo test -p js\n");
        assert_eq!(found(), []);
        write(workflow, "jobs:\n  js:\n    steps:\n      - run: cargo test -p js\n");
        let hits = found();
        let shown: Vec<_> = hits.iter().map(|hit| (hit.path.as_str(), hit.line, hit.test.as_str(), hit.note.as_str())).collect();
        assert_eq!(shown, [(test, 4, "suite", "skips without files, and no workflow runs `cargo xtask test262`")]);
        assert!(touches(&hits[0], Some(&[4].into())));
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("never-fetched: run the command in a workflow"), "{failed}");
        let gone = all(root, &[".github/workflows/gone.yml".to_owned()]).unwrap_err();
        assert!(gone.starts_with(".github/workflows/gone.yml: cannot be read"), "{gone}");
    }
}
