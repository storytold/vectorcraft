//! The `inherited-access` rule: a test that compares the whole access list of a file on Windows, which can
//! hold entries that the file inherits from its folder.
//!
//! The entries of the folder that the tests run in differ between computers, and a file that is replaced can
//! inherit them again with the same text. So the result of such a test depends on the folder. A file with a
//! protected list (`D:P` in SDDL, `icacls /inheritance:r`) takes nothing from it.
//!
//! The rule reads the functions of the test's file that read an access list with one of [`READS`] and return
//! it, which is anything but nothing or a `bool`. It reports an assertion that compares what one of them
//! returns, also through locals, when the test has not protected a file before it read the list: with one of
//! [`PROTECTS`], or with a function of the file that has one. Code that a `cfg` or an `if cfg!(…)` leaves out on
//! Windows does not count, and neither does a comparison of a part of the list ([`PARTS`]). The rule does not
//! check that the protected file is the one that is compared, and does not find a list that the test reads
//! without a function of its own.

use std::collections::BTreeSet;

use super::flow::{Callable, callables};
use super::os_paths::{cfg_branches, grouping_paren, listed_items};
use super::{
    File, Hit, Rule, Target, WINDOWS_TARGET, annotation_start, assignment_reaches, blank, block_close, calls_at, cfg_spans_of, cfg_value_in_build,
    conditional_body, contains, enclosing_open, guard_arg_count, in_regions, is_assert_macro, is_assignment, is_ident, let_binding, macro_calls,
    matching, skip_turbofish, skip_ws, statement_end, statement_start, words,
};

/// What reads the access list of a file.
const READS: &[&str] =
    &["\"icacls\"", "Get-Acl", "ConvertSecurityDescriptorToStringSecurityDescriptor", "GetNamedSecurityInfo", "GetFileSecurity", "GetSecurityInfo"];

/// What makes a list that takes nothing from the folder.
const PROTECTS: &[&str] = &["/inheritance:r", "/inheritance:d", "D:P", "D:AIP", "SetAccessRuleProtection", "PROTECTED_DACL_SECURITY_INFORMATION"];

/// Methods that choose entries of a list, or look for one.
const PARTS: &[&[u8]] = &[b"all", b"any", b"contains", b"ends_with", b"filter", b"filter_map", b"find", b"matches", b"starts_with"];

/// A local that holds a list, or a closure that returns one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct List<'a> {
    name: &'a str,
    /// Its `let`, or the value that an assignment gives it.
    since: usize,
    /// Where the test reads the list.
    read: usize,
}

/// The hits in `file`, whose module the `module_cfgs` predicates gate.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !READS.iter().any(|name| contains(file.src, name.trim_matches('"').as_bytes())) {
        return vec![];
    }
    let targets = [WINDOWS_TARGET, Target { arch: "aarch64", ..WINDOWS_TARGET }];
    let mut hits: Vec<Hit> = targets.iter().flat_map(|target| hits_on(target, file, module_cfgs)).collect();
    hits.sort();
    hits.dedup();
    hits
}

/// The hits in what a test build for `target` has of `file`.
fn hits_on(target: &Target, file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let is_off = |pred: &str| cfg_value_in_build(pred, target, true) == Some(false);
    if module_cfgs.iter().any(|pred| is_off(pred)) {
        return vec![];
    }
    // The source as the target builds it, with the other code blank.
    let mut src = file.src.to_vec();
    for cfg in cfg_spans_of(&file.m, file.src, true).into_iter().filter(|cfg| is_off(&cfg.pred)) {
        // The braces of a module stay when the attribute is inside it.
        let (from, to) = cfg.span;
        let span = if file.m.get(from) == Some(&b'{') { (from + 1, to) } else { (from, to + 1) };
        blank(&mut src, span.0, span.1);
    }
    let (excluded, known) = cfg_branches(file, target);
    for (open, close) in excluded {
        blank(&mut src, open + 1, close);
    }
    let src = String::from_utf8_lossy(&src);
    let file = &File::new(file.path, &src);
    let m = &file.m;
    let has = |(from, to): (usize, usize), names: &[&str]| {
        let code = file.src_norm((from, to));
        names.iter().any(|name| code.contains(name))
    };
    let all = callables(m);
    let is_helper =
        |own: &&Callable| own.scope.is_none() && in_regions(&file.regions, own.body.0) && !file.tests.iter().any(|test| test.open == own.body.0);
    let helpers: Vec<&Callable> = all.iter().filter(is_helper).collect();
    let named = |is: &dyn Fn(&Callable) -> bool| helpers.iter().filter(|own| is(own)).map(|own| own.name.as_str()).collect::<BTreeSet<_>>();
    // A function that protects the file and reads its list gives a protected one.
    let readers = named(&|own| gives_text(m, own) && has(own.body, READS) && !has(own.body, PROTECTS));
    let protecting = named(&|own| has(own.body, PROTECTS));
    let mut hits = vec![];
    for test in &file.tests {
        let mut reads = calls_of(m, (test.open, test.close), &readers);
        reads.retain(|&at| is_whole(m, at));
        if reads.is_empty() {
            continue;
        }
        let lists = lists(m, (test.open, test.close), &reads, &known);
        let protects = |part: &(usize, usize)| has(*part, PROTECTS) || !calls_of(m, *part, &protecting).is_empty();
        let is_open = |read: usize| !parts_that_run(m, &all, (test.open, read)).iter().any(protects);
        for call in macro_calls(m, test.open, test.close).into_iter().filter(|call| is_assert_macro(&call.name)) {
            let operands = call.args.get(..guard_arg_count(&call.name)).unwrap_or_default();
            let (Some(&(from, _)), Some(&(_, to))) = (operands.first(), operands.last()) else { continue };
            // One operand compares only with a `==` or a `!=` in it.
            if operands.len() == 1 && !m[from..to].windows(2).any(|sign| matches!(sign, b"==" | b"!=")) {
                continue;
            }
            // Where the test reads the lists that the assertion compares.
            let direct = reads.iter().copied().filter(|&at| from <= at && at < to);
            let through = lists.iter().flat_map(|&list| list_uses(m, list, (from, to), &known).map(move |at| read_at(m, list, at)));
            if direct.chain(through).any(|at| is_open(last_run(m, &all, at, to))) {
                let note = format!("{}! compares an access list that can hold entries of the folder", call.name);
                hits.push(file.hit(call.at, Rule::InheritedAccess, &test.name, note));
            }
        }
    }
    hits
}

/// Whether the function returns something else than nothing or a `bool`.
fn gives_text(m: &[u8], own: &Callable) -> bool {
    let head = &m[own.span.0..own.body.0];
    let Some(arrow) = head.windows(2).rposition(|sign| sign == b"->") else { return false };
    head[arrow + 2..].trim_ascii() != b"bool"
}

/// Where the functions `names` are called in the span.
fn calls_of(m: &[u8], (from, to): (usize, usize), names: &BTreeSet<&str>) -> Vec<usize> {
    calls_at(m, from, to).into_iter().filter(|(_, name, method)| !method && names.contains(name.as_str())).map(|(at, ..)| at).collect()
}

/// Where the code at `at` runs for the last time before `until`: at the last use of the named closure of `all` that
/// it is in, or at `at` itself.
fn last_run(m: &[u8], all: &[Callable], at: usize, until: usize) -> usize {
    let closures = all.iter().filter_map(|own| Some((own, own.scope?)));
    let around = closures.filter(|(own, scope)| own.body.0 <= at && at < own.body.1 && scope.0 < until).min_by_key(|(own, _)| own.body.0);
    let used = around.and_then(|(own, scope)| words(m, own.name.as_bytes(), scope.0, until.min(scope.1)).last().copied());
    used.map_or(at, |used| last_run(m, all, used, until))
}

/// The parts of `from..to` without the bodies of those functions and named closures of `all` that nothing else
/// there names, so that they do not run before `to`.
fn parts_that_run(m: &[u8], all: &[Callable], (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    // Its declaration is the one use of the name.
    let is_idle = |own: &&Callable| {
        let uses = words(m, own.name.as_bytes(), from, to);
        from < own.body.0 && own.body.1 < to && uses.into_iter().filter(|at| !(own.body.0..own.body.1).contains(at)).count() < 2
    };
    let mut idle: Vec<(usize, usize)> = all.iter().filter(is_idle).map(|own| own.body).collect();
    idle.sort_unstable();
    let mut parts = vec![];
    let mut start = from;
    for (open, close) in idle {
        if start < open {
            parts.push((start, open));
        }
        start = start.max(close);
    }
    parts.push((start.min(to), to));
    parts
}

/// Whether the name or the call at `at` gives the whole list: no method of [`PARTS`] is called on it.
fn is_whole(m: &[u8], at: usize) -> bool {
    // After the name at `at`, and the arguments of a call.
    let after = |at: usize| {
        let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, end));
        if m.get(open) == Some(&b'(') { matching(m, open).map_or(m.len(), |close| close + 1) } else { end }
    };
    let mut end = after(at);
    loop {
        let next = skip_ws(m, end);
        end = match m.get(next) {
            Some(b'?') => next + 1,
            Some(b'.') => {
                let name = skip_ws(m, next + 1);
                let len = m[name..].iter().take_while(|&&c| is_ident(c)).count();
                if PARTS.contains(&&m[name..name + len]) {
                    return false;
                }
                // A `..` has no name after its first dot.
                if len == 0 {
                    return true;
                }
                after(name)
            }
            // The methods after `(&list)` are called on the list too.
            Some(b')') if enclosing_open(m, next).is_some_and(|open| grouping_paren(m, open)) => next + 1,
            _ => return true,
        };
    }
}

/// The uses of a whole list in `from..to` through the local of `list`, up to the assignment that gives the local
/// another value. One that may not run, as under a condition, leaves the list in it, and so does one that makes
/// the value from the local itself. The blocks at `known` run for sure.
fn list_uses<'a>(
    m: &'a [u8],
    List { name, since, .. }: List<'a>,
    (from, to): (usize, usize),
    known: &'a [usize],
) -> impl Iterator<Item = usize> + 'a {
    let bound = move |at: usize| let_binding(m, name.as_bytes(), at);
    // For an assignment, the binding is already in scope at the source of the value.
    let binding = words(m, b"let", since, since + 3).first().copied().or_else(|| bound(since));
    let named = move |from: usize| words(m, name.as_bytes(), from, to).into_iter().filter(move |&at| bound(at) == binding);
    let replaces = |&(_, eq, end): &(usize, usize, usize)| words(m, name.as_bytes(), eq, end).is_empty();
    let writes: Vec<_> = named(since + 1).filter_map(|at| assignment(m, at)).filter(replaces).map(|(start, _, end)| (start, end)).collect();
    let is_replaced = move |at: usize| writes.iter().any(|&(start, end)| end <= at && assignment_reaches(m, start, at, known));
    named(from.max(since + 1)).filter(move |&at| is_whole(m, at) && !is_replaced(at))
}

/// The statement that assigns to the local named at `at`, as `own = …;` or `(own, size) = …;`: its start, its `=` and
/// its end.
fn assignment(m: &[u8], at: usize) -> Option<(usize, usize, usize)> {
    let start = skip_ws(m, statement_start(m, 0, at));
    let in_target = |c: &u8| is_ident(*c) || c.is_ascii_whitespace() || matches!(c, b',' | b'(' | b')');
    let eq = at + m[at..].iter().position(|c| !in_target(c))?;
    let assigns = is_assignment(m, eq) && m[start..at].iter().all(in_target) && words(m, b"let", start, at).is_empty();
    assigns.then(|| (start, eq, statement_end(m, eq).min(block_close(m, start))))
}

/// Where the test reads the list that the use at `at` of `list` gives: there when it calls a closure.
fn read_at(m: &[u8], list: List, at: usize) -> usize {
    if m.get(skip_ws(m, at + list.name.len())) == Some(&b'(') { at } else { list.read }
}

/// The part of the pattern in `from..eq` that gets the value at `at` after the `=` at `eq`, and where the value of
/// that part starts: `own` and `access(&path)` in `let (own, size) = (access(&path), 3)`. It is the whole pattern
/// when its parts do not match those of the value, and `None` when a `..` leaves the value out.
fn target_of(m: &[u8], (from, eq): (usize, usize), at: usize) -> Option<((usize, usize), usize)> {
    let of_let = words(m, b"let", from, eq).first().copied();
    let start = of_let.map_or(from, |at| at + "let".len());
    let mut names = (start, annotation_start(m, start, eq));
    // The value in the condition of an `if` or a `while` ends at the body.
    let body = of_let.filter(|&at| from < at).and_then(|_| conditional_body(m, eq + 1));
    let mut value = (eq + 1, body.unwrap_or_else(|| statement_end(m, eq + 1).min(block_close(m, from))));
    loop {
        let (targets, values) = (listed_items(m, names), listed_items(m, value));
        let Some(own) = values.iter().position(|&(from, to)| from <= at && at < to) else { break };
        let after = values.len() - own;
        names = match targets.iter().position(|&(from, to)| m[from..to].trim_ascii() == b"..") {
            None if targets.len() == values.len() => targets[own],
            None => break,
            Some(rest) if own < rest => targets[own],
            Some(rest) if after < targets.len() - rest => targets[targets.len() - after],
            Some(_) => return None,
        };
        value = values[own];
    }
    Some((names, value.0))
}

/// The locals that hold a list in the span: the names before the `=` of a statement with one of the calls
/// `reads`, and those that get the value of such a local.
fn lists<'a>(m: &'a [u8], (open, close): (usize, usize), reads: &[usize], known: &[usize]) -> BTreeSet<List<'a>> {
    let mut found = BTreeSet::new();
    // Each place that gives a list, and where the test reads that list.
    let mut uses: Vec<(usize, usize)> = reads.iter().map(|&at| (at, at)).collect();
    while let Some((at, read)) = uses.pop() {
        let from = skip_ws(m, statement_start(m, open, at));
        let assigns = |i: &usize| m[*i] == b'=' && !matches!(m[i + 1], b'=' | b'>') && !matches!(m[i - 1], b'=' | b'!' | b'<' | b'>');
        let Some(end) = (from + 1..at).find(assigns) else { continue };
        let Some((target, value)) = target_of(m, (from, end), at) else { continue };
        // Another local only gets the value itself. What a function makes of a list is not followed.
        if !reads.contains(&at) && !m[value..at].iter().all(|&c| c.is_ascii_whitespace() || matches!(c, b'&' | b'(')) {
            continue;
        }
        let since = words(m, b"let", from, end).first().copied().unwrap_or(at);
        let names = m[target.0..target.1].split(|&c| !is_ident(c)).filter_map(|name| std::str::from_utf8(name).ok());
        for name in names.filter(|name| name.starts_with(|c: char| c.is_ascii_lowercase()) && !matches!(*name, "mut" | "ref")) {
            let list = List { name, since, read };
            if found.insert(list) {
                uses.extend(list_uses(m, list, (at + 1, close), known).map(|at| (at, read_at(m, list, at))));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Origin, base_hits, counts_unchanged, finish, lint_file, was_reported};
    use super::Hit;

    const FILE: &str = "crates/format/src/replace.rs";

    /// The functions that the tests call.
    const HELPERS: &str = r#"
    fn access(file: &Path) -> String {
        String::from_utf8(Command::new("icacls").arg(file).output().unwrap().stdout).unwrap()
    }
    fn protected(file: &Path) -> bool {
        Command::new("powershell").args(["-Command", "(Get-Acl .).AreAccessRulesProtected"]).output().unwrap().status.success()
    }
    fn change(file: &Path, args: &[&str]) {
        Command::new("icacls").arg(file).args(args).output().unwrap();
    }
    fn make_private(file: &Path) {
        change(file, &["/inheritance:r"]);
    }
"#;

    /// A file with a test that has `body`.
    fn with_test(body: &str) -> String {
        format!("#[cfg(test)]\nmod tests {{{HELPERS}\n    #[test]\n    fn a_save_keeps_the_list() {{\n{body}\n    }}\n}}\n")
    }

    /// The hits in the source `src` of a module under the `cfg` predicates `gates`.
    fn hits_under(src: &str, gates: &[&str]) -> Vec<Hit> {
        let module_cfgs = [(FILE.to_owned(), gates.iter().map(|&gate| gate.to_owned()).collect())].into();
        let hits = lint_file(FILE, src, &Ctx { module_cfgs, ..Ctx::default() });
        hits.into_iter().filter(|hit| hit.rule.id() == "inherited-access").collect()
    }

    fn hits_in(body: &str) -> Vec<Hit> {
        hits_under(&with_test(body), &[])
    }

    #[test]
    fn a_list_that_can_hold_entries_of_the_folder_is_reported() {
        for body in [
            "        let own = access(&path);\n        save(&path);\n        assert_eq!(access(&path), own);",
            "        let (own, size) = (access(&path), 3);\n        let now = read(&path);\n        assert_eq!((now, 3), (own, size));",
            "        let mut own = String::new();\n        save(|| own = access(&path));\n        assert!(own == before);",
            "        change(&path, &[\"/deny\", \"me:(WD)\"]);\n        assert_ne!(access(&path), before);",
            // Protected only after the comparison, and only on another system.
            "        assert_eq!(access(&path), before);\n        make_private(&path);",
            "        #[cfg(unix)]\n        make_private(&path);\n        assert_eq!(access(&path), before);",
            "        #[cfg(unix)]\n        set_list(&path, \"D:P(A;;FA;;;OW)\");\n        assert_eq!(access(&path), before);",
            "        if cfg!(unix) {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            "        if cfg!(windows) {\n            keep(&path);\n        } else {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            // Protected only after the test read one of the lists.
            "        let own = access(&path);\n        make_private(&path);\n        assert_eq!(access(&path), own);",
            "        let read = || access(&path);\n        let own = read();\n        make_private(&path);\n        assert_eq!(read(), own);",
            // Nothing runs what protects the file.
            "        let _later = || make_private(&path);\n        assert_eq!(access(&path), before);",
            "        let _later = move || { set_list(&path, \"D:P(A;;FA;;;OW)\"); };\n        assert_eq!(access(&path), before);",
            "        fn later(path: &Path) {\n            make_private(path);\n        }\n        assert_eq!(access(&path), before);",
            // The list goes through a second local.
            "        let own = access(&path);\n        let expected = &own;\n        assert_eq!(now, *expected);",
            "        assert_eq!(access(&path).trim().to_owned(), before);",
            "        assert_eq!((&access(&path)).trim(), before);",
            // The folder adds to the number of entries too.
            "        assert_eq!(access(&path).lines().count(), 1);",
            "        #[cfg(all(windows, target_arch = \"aarch64\"))]\n        assert_eq!(access(&path), before);",
        ] {
            let hits = hits_in(body);
            assert_eq!(hits.len(), 1, "{body}: {hits:?}");
            assert_eq!(hits[0].test, "a_save_keeps_the_list");
        }
    }

    #[test]
    fn a_protected_list_and_other_checks_are_not_reported() {
        for body in [
            "        make_private(&path);\n        let own = access(&path);\n        save(&path);\n        assert_eq!(access(&path), own);",
            "        set_list(&path, \"D:P(A;;FA;;;OW)\");\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        protect();\n        assert_eq!(access(&path), before);",
            "        with_folder(|| make_private(&path));\n        assert_eq!(access(&path), before);",
            "        fn protect(path: &Path) {\n            make_private(path);\n        }\n        protect(&path);\n        assert_eq!(access(&path), before);",
            "        if cfg!(windows) {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            "        if cfg!(unix) {\n            assert_eq!(access(&path), before);\n        }",
            "        fn private_list(path: &Path) -> String {\n            set_list(path, \"D:P(A;;FA;;;OW)\");\n            shown(Command::new(\"icacls\").arg(path))\n        }\n        let own = private_list(&path);\n        assert_eq!(own, before);",
            // A closure reads the list where the test calls it.
            "        let read = || access(&path);\n        make_private(&path);\n        assert_eq!(read(), before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        make_private(&path);\n        read();\n        assert_eq!(own, before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        make_private(&path);\n        assert_eq!({ read(); own.clone() }, before);",
            // One entry, and whether the list is protected.
            "        assert!(access(&path).contains(\"me:(F)\"));",
            "        assert_eq!(access(&path).contains(\"me:(F)\"), true);",
            "        assert_eq!((&access(&path)).contains(\"me:(F)\"), true);",
            "        assert!(access(&path).lines().all(|line| line != explicit_deny));",
            // Another local of the name, before the one with the list.
            "        let expected = 3;\n        assert_eq!(size, expected);\n        let own = access(&path);\n        let expected = own;\n        keep(expected);",
            "        let own = access(&path);\n        assert_eq!(own.lines().filter(|line| line.contains(\"me\")).count(), 1);",
            "        let listed = access(&path).contains(\"me:(F)\");\n        assert_eq!(listed, true);",
            "        let own = access(&path);\n        let size = bytes(&own);\n        assert_eq!(size, 3);",
            "        assert_eq!(protected(&path), true);",
            "        #[cfg(not(windows))]\n        assert_eq!(access(&path), before);",
            "        let own = access(&path);\n        assert_eq!(size(&path), 3, \"{own}\");",
        ] {
            assert_eq!(hits_in(body), [], "{body}");
        }
    }

    #[test]
    fn a_list_is_followed_only_through_its_binding() {
        for (body, count) in [
            ("let own = access(&path); keep(&own); let own = 3; assert_eq!(own, 3);", 0),
            ("let own = access(&path); let own = 3; let alias = own; assert_eq!(alias, 3);", 0),
            ("let own = access(&path); { let own = 3; assert_eq!(own, 3); } assert_eq!(own, before);", 1),
            ("let own = 3; { let own = access(&path); keep(&own); } assert_eq!(own, 3);", 0),
            ("let own = access(&path); let own = 3; let own = access(&path); assert_eq!(own, before);", 1),
            ("let own = access(&path); let own = own; assert_eq!(own, before);", 1),
            // An assignment replaces the list, unless it may not run or keeps the value.
            ("let mut own = access(&path); own = String::new(); assert_eq!(own, String::new());", 0),
            ("let (mut own, mut size) = (access(&path), 3); (own, size) = (String::new(), 4); assert_eq!(own, String::new());", 0),
            ("let mut own = access(&path); let kept = own; own = String::new(); assert_eq!(kept, before);", 1),
            ("let mut own = access(&path); if web { own = String::new(); } assert_eq!(own, before);", 1),
            ("let mut own = access(&path); own = own.trim().to_owned(); assert_eq!(own, before);", 1),
            ("let mut own = access(&path); if cfg!(windows) { own = String::new(); } assert_eq!(own, String::new());", 0),
            ("let mut own = access(&path); own = { own.trim().to_owned() }; assert_eq!(own, before);", 1),
            ("let mut own = access(&path); make_private(&path); own = access(&path); assert_eq!(own, before);", 0),
            ("let mut own = access(&path); assert_eq!(own, before); own = String::new();", 1),
            // Each name of a pattern has its own value.
            ("let (own, size) = (access(&path), 3); assert_eq!(size, 3);", 0),
            ("let (own, size) = (access(&path), 3); assert_eq!(own, before);", 1),
            ("let (size, own): (usize, String) = (3, access(&path)); assert_eq!(size, 3);", 0),
            ("let ((size, own), count) = ((3, access(&path)), 4); assert_eq!((size, count), (3, 4));", 0),
            ("let ((size, own), count) = ((3, access(&path)), 4); assert_eq!(own, before);", 1),
            ("let (size, .., own) = (3, 4, 5, access(&path)); assert_eq!(size, 3);", 0),
            ("let (size, .., own) = (3, 4, 5, access(&path)); assert_eq!(own, before);", 1),
            ("let (size, ..) = (3, access(&path)); assert_eq!(size, 3);", 0),
            ("let [own, want] = [access(&path), expected()]; assert_eq!(want, before);", 0),
            ("let own = access(&path); let (size, now) = (3, own); assert_eq!(now, before);", 1),
            ("if let (own, size) = (access(&path), 3) { assert_eq!(size, 3); }", 0),
        ] {
            let hits = hits_in(body);
            assert_eq!(hits.len(), count, "{body}: {hits:?}");
        }
    }

    #[test]
    fn a_module_that_windows_does_not_build_is_left_out() {
        let src = with_test("        assert_eq!(access(&path), before);");
        assert_eq!(hits_under(&src, &["windows"]).len(), 1);
        assert_eq!(hits_under(&src, &["unix"]), []);
        // The attribute is inside the module, whose braces stay.
        let inner = src.replace("mod tests {", "mod tests {\n    #![cfg(unix)]");
        assert_ne!(inner, src);
        assert_eq!(hits_under(&inner, &[]), []);
        assert_eq!(hits_under(&inner.replace("cfg(unix)", "cfg(windows)"), &[]).len(), 1);
    }

    #[test]
    fn a_comparison_counts_when_the_test_stops_protecting_the_file() {
        let body = "        make_private(&path);\n        assert_eq!(access(&path), before);";
        let (base, now) = (with_test(body), with_test(&body.replace("make_private(&path);", "")));
        let hits = hits_under(&now, &[]);
        let [hit] = hits.as_slice() else { panic!("{hits:?}") };
        let origin = Origin { path: FILE.to_owned(), lines: (hit.line, hit.line), moved: false };
        for (before, known) in [(&base, false), (&now, true)] {
            let at_base = base_hits([FILE].into(), &|_| Some(before.clone()), &Ctx::default());
            assert_eq!(was_reported(hit, Some(&origin), &at_base), known);
        }
        assert!(counts_unchanged(hit));
    }

    #[test]
    fn the_hit_says_how_to_protect_the_file_and_takes_a_reason() {
        let body = "        assert_eq!(access(&path), before);";
        let failed = finish(&hits_in(body), 0, 1, "main").unwrap_err();
        assert!(failed.contains("inherited-access") && failed.contains("/inheritance:r"), "{failed}");
        assert_eq!(hits_in(&format!("        // test-lint: allow inherited-access the folder is protected\n{body}")), []);
    }
}
