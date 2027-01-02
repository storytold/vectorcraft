//! The `inherited-access` rule: a test that compares the whole access list of a file on Windows, which can
//! hold entries that the file inherits from its folder.
//!
//! The entries of the folder that the tests run in differ between computers, and a file that is replaced can
//! inherit them again with the same text. So the result of such a test depends on the folder. A file with a
//! protected list (`D:P` in SDDL, `icacls /inheritance:r`) takes nothing from it.
//!
//! The rule reads the functions of the test's file that read an access list with one of [`READS`] and return
//! it, which is anything but nothing or a `bool`. It reports an assertion that compares what one of them
//! returns, also through locals, when the test has not protected a file before: with one of [`PROTECTS`], or
//! with a function of the file that has one. The message of an assertion and a printed text protect nothing, and
//! neither does a closure that the test only drops. Code that a `cfg` leaves out on Windows does not count, and
//! neither does a comparison of a part of the list ([`PARTS`]). The rule does not check that the protected
//! file is the one that is compared, and does not find a list that the test reads without a function of its
//! own.

use std::collections::BTreeSet;

use super::flow::{Callable, arguments, callables, is_dropped};
use super::os_paths::grouping_paren;
use super::{
    File, Hit, Rule, Target, WINDOWS_TARGET, blank, calls_at, cfg_spans_of, cfg_value_in_build, contains, enclosing_open, guard_arg_count,
    in_regions, is_assert_macro, is_ident, let_binding, macro_calls, matching, norm, skip_turbofish, skip_ws, statement_start, words,
};

/// What reads the access list of a file.
const READS: &[&str] =
    &["\"icacls\"", "Get-Acl", "ConvertSecurityDescriptorToStringSecurityDescriptor", "GetNamedSecurityInfo", "GetFileSecurity", "GetSecurityInfo"];

/// What makes a list that takes nothing from the folder.
const PROTECTS: &[&str] = &["/inheritance:r", "/inheritance:d", "D:P", "D:AIP", "SetAccessRuleProtection", "PROTECTED_DACL_SECURITY_INFORMATION"];

/// Methods that choose entries of a list, or look for one.
const PARTS: &[&[u8]] = &[b"all", b"any", b"contains", b"ends_with", b"filter", b"filter_map", b"find", b"matches", b"starts_with"];

/// Macros that print a text or panic with one.
const SHOWS: &[&str] = &["eprint", "eprintln", "panic", "print", "println", "todo", "unimplemented", "unreachable"];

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
    for (from, to) in shown_text(file) {
        blank(&mut src, from, to);
    }
    let src = String::from_utf8_lossy(&src);
    let file = &File::new(file.path, &src);
    let m = &file.m;
    let has = |(from, to): (usize, usize), names: &[&str]| {
        let code = file.src_norm((from, to));
        names.iter().any(|name| code.contains(name))
    };
    let all = callables(m);
    let functions = all.iter().filter(|own| own.scope.is_none() && in_regions(&file.regions, own.body.0));
    let helpers: Vec<&Callable> = functions.filter(|own| !file.tests.iter().any(|test| test.open == own.body.0)).collect();
    let named = |is: &dyn Fn(&Callable) -> bool| helpers.iter().filter(|own| is(own)).map(|own| own.name.as_str()).collect::<BTreeSet<_>>();
    let readers = named(&|own| gives_text(m, own) && has(own.body, READS));
    let protecting = named(&|own| has(own.body, PROTECTS));
    let mut hits = vec![];
    for test in &file.tests {
        let mut reads = calls_of(m, (test.open, test.close), &readers);
        reads.retain(|&at| is_whole(m, at));
        if reads.is_empty() {
            continue;
        }
        let lists = lists(m, (test.open, test.close), &reads);
        for call in macro_calls(m, test.open, test.close).into_iter().filter(|call| is_assert_macro(&call.name)) {
            let operands = call.args.get(..guard_arg_count(&call.name)).unwrap_or_default();
            let (Some(&(from, _)), Some(&(_, to))) = (operands.first(), operands.last()) else { continue };
            // One operand compares only with a `==` or a `!=` in it.
            if operands.len() == 1 && !m[from..to].windows(2).any(|sign| matches!(sign, b"==" | b"!=")) {
                continue;
            }
            let compares = reads.iter().any(|&at| from <= at && at < to) || lists.iter().any(|&list| list_uses(m, list, (from, to)).next().is_some());
            let protects = |part: &(usize, usize)| has(*part, PROTECTS) || !calls_of(m, *part, &protecting).is_empty();
            if compares && !parts_that_run(m, &all, (test.open, call.at)).iter().any(protects) {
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

/// The texts that only tell what happened: the message of an assertion, and what an `expect` and the macros of
/// [`SHOWS`] write. A call among the values that such a macro prints runs, so these values are left out.
fn shown_text(file: &File) -> Vec<(usize, usize)> {
    let m = &file.m;
    let is_text = |&(from, _): &(usize, usize)| {
        let text = &file.src[skip_ws(m, from)..];
        [&b"\""[..], b"r\"", b"r#"].iter().any(|start| text.starts_with(start))
    };
    let mut found = vec![];
    for call in macro_calls(m, 0, m.len()) {
        match guard_arg_count(&call.name) {
            0 if SHOWS.contains(&call.name.as_str()) => found.extend(call.args.into_iter().filter(is_text)),
            0 => {}
            count => found.extend(call.args.into_iter().skip(count)),
        }
    }
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if method && matches!(name.as_str(), "expect" | "expect_err") {
            found.extend(arguments(m, at).into_iter().filter(is_text));
        }
    }
    found
}

/// Whether the closure or the value in the local at `at` is not called there: it goes to `drop` or to `_`.
fn is_discarded(m: &[u8], all: &[Callable], from: usize, (at, end): (usize, usize)) -> bool {
    let head = norm(&m[statement_start(m, from, at)..at]);
    is_dropped(m, all, (at, end)) || head.trim_end_matches('&') == "let_=" && m.get(skip_ws(m, end)) == Some(&b';')
}

/// The parts of `from..to` without the bodies of functions and of closures with a name that nothing else there
/// uses, so that they do not run before `to`. To drop a closure is no use of it, and neither is a call in a body
/// that does not run. `all` are the functions and the closures of the file.
fn parts_that_run(m: &[u8], all: &[Callable], (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    let inside: Vec<&Callable> = all.iter().filter(|own| from < own.body.0 && own.body.1 < to).collect();
    let mut idle: Vec<(usize, usize)> = vec![];
    loop {
        let is_used = |own: &Callable, at: usize| {
            let in_body = |body: &(usize, usize)| (body.0..body.1).contains(&at);
            !in_body(&own.body) && !idle.iter().any(in_body) && !is_discarded(m, all, from, (at, at + own.name.len()))
        };
        // Its declaration is the one use of the name.
        let is_idle = |own: &&&Callable| {
            let uses = words(m, own.name.as_bytes(), from, to).into_iter().filter(|&at| is_used(own, at));
            !idle.contains(&own.body) && uses.count() < 2
        };
        let more: Vec<(usize, usize)> = inside.iter().filter(is_idle).map(|own| own.body).collect();
        if more.is_empty() {
            break;
        }
        idle.extend(more);
    }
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

/// The uses of a whole list in `from..to` through the local `name` that got it at `since`.
fn list_uses<'a>(m: &'a [u8], (name, since): (&'a str, usize), (from, to): (usize, usize)) -> impl Iterator<Item = usize> + 'a {
    let bound = move |at| let_binding(m, name.as_bytes(), at);
    // For an assignment, the binding is already in scope at the source of the value.
    let binding = words(m, b"let", since, since + 3).first().copied().or_else(|| bound(since));
    words(m, name.as_bytes(), from.max(since + 1), to).into_iter().filter(move |&at| bound(at) == binding && is_whole(m, at))
}

/// The locals that hold a list in the span, each with its `let`, or with the value that an assignment gives it:
/// the names before the `=` of a statement with one of the calls `reads`, and those that get the value of such
/// a local.
fn lists<'a>(m: &'a [u8], (open, close): (usize, usize), reads: &[usize]) -> BTreeSet<(&'a str, usize)> {
    let mut found = BTreeSet::new();
    let mut uses = reads.to_vec();
    while let Some(at) = uses.pop() {
        let from = skip_ws(m, statement_start(m, open, at));
        let assigns = |i: &usize| m[*i] == b'=' && !matches!(m[i + 1], b'=' | b'>') && !matches!(m[i - 1], b'=' | b'!' | b'<' | b'>');
        let Some(end) = (from + 1..at).find(assigns) else { continue };
        // Another local only gets the value itself. What a function makes of a list is not followed.
        if !reads.contains(&at) && !m[end + 1..at].iter().all(|&c| c.is_ascii_whitespace() || matches!(c, b'&' | b'(')) {
            continue;
        }
        let since = words(m, b"let", from, end).first().copied().unwrap_or(at);
        let names = m[from..end].split(|&c| !is_ident(c)).filter_map(|name| std::str::from_utf8(name).ok());
        for name in names.filter(|name| name.starts_with(|c: char| c.is_ascii_lowercase()) && !matches!(*name, "let" | "mut" | "ref")) {
            let list = (name, since);
            if found.insert(list) {
                uses.extend(list_uses(m, list, (at + 1, close)));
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
            // Nothing runs what protects the file.
            "        let _later = || make_private(&path);\n        assert_eq!(access(&path), before);",
            "        let _later = move || { set_list(&path, \"D:P(A;;FA;;;OW)\"); };\n        assert_eq!(access(&path), before);",
            "        fn later(path: &Path) {\n            make_private(path);\n        }\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        drop(protect);\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        let _ = &protect;\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        let later = || protect();\n        drop(later);\n        assert_eq!(access(&path), before);",
            // A text that is only shown protects nothing.
            "        assert!(!protected(&path), \"D:P must be absent\");\n        assert_eq!(access(&path), before);",
            "        assert_eq!(size(&path), 3, \"{} {}\", \"/inheritance:r\", name);\n        assert_eq!(access(&path), before);",
            "        println!(\"no D:P in {path:?}\");\n        assert_eq!(access(&path), before);",
            "        open(&path).expect(r\"a list with D:P\");\n        assert_eq!(access(&path), before);",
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
            "        let protect = || make_private(&path);\n        protect();\n        drop(protect);\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        let _ = protect();\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        let first = || protect();\n        first();\n        assert_eq!(access(&path), before);",
            // The assertion and the macro run what protects the file.
            "        assert!(set_list(&path, \"D:P(A;;FA;;;OW)\"), \"no list\");\n        assert_eq!(access(&path), before);",
            "        println!(\"{:?}\", set_list(&path, \"D:P(A;;FA;;;OW)\"));\n        assert_eq!(access(&path), before);",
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
