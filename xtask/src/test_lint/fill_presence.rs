//! The `fill-presence` rule: an assertion that some path of a list is filled, whatever its shape.
//!
//! `assert!(paths(&art).iter().any(|(_, fill, _)| *fill))` passes when the code under test fills the box
//! around the shape, or another path of the page. Check the filled path as well: its bounds, or a point
//! that its fill covers and a point near it that the fill leaves out.
//!
//! The rule reads the parts of an `assert!` in a test that `&&` joins. It reports `list.iter().any(…)` when the
//! closure looks only at the fill of an entry: a tuple whose one name is `fill` or `filled`, or an object
//! whose `appearance` has a fill.
//!
//! These are not reported:
//!
//! - A closure that looks at anything else, such as the color, the bounds or the name of the entry.
//! - A list that a `filter`, `skip` or `take` of the chain, of its `let` or of a function of the file it calls narrows.
//! - A test that uses the list for more than its length or a second such assertion: a loop over it, an
//!   entry taken from it, or a call that gets it. A list that is written as an expression counts as used
//!   when the test has the same expression again, also for another value of its names, unless it has a
//!   `&mut`, which can give another list each time.
//! - A test that also asserts that no entry of another list passes the same closure, as before and after a
//!   command that removes the fill.
//! - A closure passed by name, a list that a loop, a pattern or a parameter gives, and an assertion in a
//!   function that the test calls.

use super::empty_maximum::{call_end, parts, plain};
use super::flow::{Callable, Source, Span, arguments, binding, callables, called, locals, receiver, unborrowed};
use super::{
    File, Hit, PLAIN_ASSERTS, Rule, TestFn, calls_at, enclosing_open, is_ident, item_at, macro_calls, norm, skip_ws, statement_start, words,
};

/// The names of a tuple's entry that says whether its path is filled.
const FLAGS: &[&str] = &["fill", "filled", "is_filled", "has_fill"];

/// Methods that select some of the entries of a list.
const NARROWS: &[&str] = &["filter", "filter_map", "skip", "skip_while", "take", "take_while", "view"];

/// Functions and methods that give a part of a picture.
const CROPS: &[&str] = &["crop", "crop_imm", "sub_image"];

/// An `.any(…)` over the entries of a list.
pub(super) struct Asked {
    /// The list, without its `iter()`.
    pub(super) list: Span,
    /// From the list to the end of the `.any(…)`.
    pub(super) whole: Span,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if words(&file.m, b"any", 0, file.m.len()).is_empty() {
        return vec![];
    }
    only_asked(file, Rule::FillPresence, "a filled path of any shape passes this check", asked)
}

/// The assertions of the file's tests that need an `.any(…)` that `asked` finds, when the test does not
/// use the list again.
pub(super) fn only_asked(file: &File, rule: Rule, note: &str, asked: fn(&[u8], Span) -> Option<Asked>) -> Vec<Hit> {
    let m = &file.m;
    let all = callables(m);
    let mut hits = vec![];
    for t in &file.tests {
        let calls = macro_calls(m, t.open, t.close);
        let mut found = vec![];
        for a in calls.iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())) {
            let Some(&condition) = a.args.first() else { continue };
            found.extend(parts(m, condition).into_iter().filter_map(|part| Some((a.at, condition, asked(m, part)?))));
        }
        // What does not look at the entry: these assertions and the messages of every assertion.
        let mut idle: Vec<Span> = found.iter().map(|(.., asked)| asked.whole).collect();
        for a in &calls {
            let operands = match a.name.as_str() {
                name if PLAIN_ASSERTS.contains(&name) => 1,
                "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" | "prop_assert_eq" | "prop_assert_ne" => 2,
                _ => continue,
            };
            idle.extend(a.args.iter().skip(operands));
        }
        // `assert!(!after.iter().any(…))` with the same closure: the test is about whether there is an entry.
        let closure = |asked: &Asked| {
            let text = norm(&m[asked.whole.0..asked.whole.1]);
            text.rsplit_once(".any(").map(|(_, closure)| closure.to_owned())
        };
        let conditions = calls.iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())).filter_map(|a| a.args.first());
        let denied: Vec<_> = conditions
            .flat_map(|&condition| parts(m, condition))
            .map(|(from, to)| (skip_ws(m, from), to))
            .filter(|&(from, _)| m[from] == b'!')
            .filter_map(|(from, to)| closure(&asked(m, (from + 1, to))?))
            .collect();
        for (at, condition, asked) in &found {
            let is_denied = closure(asked).is_some_and(|closure| denied.contains(&closure));
            // The test does not run the body of a function where it declares it.
            if is_denied || !declared_around(m, t, *at).is_empty() || used_again(file, &all, t, asked.list, &idle) {
                continue;
            }
            let mut hit = file.hit(*at, rule, &t.name, note.to_owned());
            hit.last = file.lines.of(condition.0 + m[condition.0..condition.1].trim_ascii_end().len());
            // A check of the entry can go from anywhere in the test.
            hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
            if !hits.contains(&hit) {
                hits.push(hit);
            }
        }
    }
    hits
}

/// The `.any(…)` that is the whole expression, when it asks only whether an entry is filled.
fn asked(m: &[u8], part: Span) -> Option<Asked> {
    let whole = unborrowed(m, part);
    let any = last_call(m, whole, &["any"])?;
    let [(pipe, close)] = arguments(m, any)[..] else { return None };
    if m.get(pipe) != Some(&b'|') {
        return None;
    }
    let params = pipe + 1 + m[pipe + 1..close].iter().position(|&c| c == b'|')?;
    if !reads_only_the_fill(&norm(&m[pipe + 1..params]), &norm(&m[params + 1..close])) {
        return None;
    }
    let each = last_call(m, receiver(m, any), &["iter", "into_iter"])?;
    Some(Asked { list: receiver(m, each), whole })
}

/// Whether a closure with the parameter `pattern` and the body `body` looks only at the fill of an entry.
fn reads_only_the_fill(pattern: &str, body: &str) -> bool {
    let pattern = pattern.trim_start_matches('&');
    let (empty, body) = body.strip_prefix('!').map_or((false, body), |body| (true, body));
    let has = |rest: &str| if empty { rest == ".is_none()" } else { rest == ".is_some()" };
    if let Some((entries, _)) = pattern.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        let mut names = entries.split(',').filter(|name| !name.is_empty() && !name.starts_with('_') && *name != "..");
        let (Some(name), None) = (names.next(), names.next()) else { return false };
        let read = body.trim_start_matches('*').strip_prefix(name);
        return FLAGS.contains(&name) && read.is_some_and(|rest| rest.is_empty() && !empty || has(rest));
    }
    let name = pattern.split(':').next().unwrap_or_default();
    let Some(rest) = body.strip_prefix(name).filter(|_| !name.is_empty()).and_then(|rest| rest.strip_prefix(".appearance")) else { return false };
    if let Some(rest) = rest.strip_prefix(".fill()") {
        let paint = || rest.strip_prefix(".is_some_and(|").and_then(|rest| rest.split_once('|'));
        return has(rest) || !empty && paint().is_some_and(|(layer, rest)| rest.strip_prefix('!').is_some_and(|rest| is_no_paint(rest, layer)));
    }
    rest == ".has_visible_fill()" && !empty || rest == ".fill_paint().is_none()" && empty
}

/// Whether `text` is the `is_none()` of the paint of `layer`, with the `)` of the call around it.
fn is_no_paint(text: &str, layer: &str) -> bool {
    text.strip_prefix(layer) == Some(".paint.is_none())")
}

/// Where the name of the method is, when `span` as a whole is a call of one of `names`.
pub(super) fn last_call(m: &[u8], span: Span, names: &[&str]) -> Option<usize> {
    let is_last = |(at, name, method): &(usize, String, bool)| *method && names.contains(&name.as_str()) && call_end(m, *at) == Some(span.1);
    calls_at(m, span.0, span.1).into_iter().find(is_last).map(|(at, ..)| at).filter(|&at| receiver(m, at).0 == span.0)
}

/// Whether the test can check the entry elsewhere: it uses `list` outside the `idle` code for more
/// than its length, or a `filter` narrows it. Also when the rule cannot tell what the list holds.
fn used_again(file: &File, all: &[Callable], t: &TestFn, list: Span, idle: &[Span]) -> bool {
    let m = &file.m;
    let mut list = unborrowed(m, list);
    while let Some(copy) = last_call(m, list, &["clone", "to_vec", "to_owned"]) {
        list = unborrowed(m, receiver(m, copy));
    }
    let text = norm(&m[list.0..list.1]);
    // Also in a function or a closure of the file that gives the list.
    let step = |name: &str, method: bool| method && NARROWS.contains(&name) || CROPS.contains(&name);
    let narrows = |(from, to): Span| calls_at(m, from, to).iter().any(|(_, name, method)| step(name, *method));
    let calls = calls_at(m, list.0, list.1).into_iter().filter(|(.., method)| !method);
    if narrows(list) || calls.flat_map(|(at, name, _)| called(file, all, &name, at)).any(|i| narrows(all[i].body)) {
        return true;
    }
    let outside = |at: usize| !idle.iter().any(|&(from, to)| from <= at && at < to);
    let measured = |at: usize| repeats(m, at, &text).is_some_and(|end| only_length(m, end));
    // A local, or what one holds: a field, an entry, a slice or the result of a method.
    let root = list.0 + m[list.0..list.1].iter().take_while(|&&c| is_ident(c)).count();
    let field = m[list.0..list.1].iter().all(|&c| is_ident(c) || c == b'.' || c.is_ascii_whitespace());
    let held = field || matches!(m[skip_ws(m, root)], b'.' | b'[');
    let local = plain(m, (list.0, root)).filter(|name| held && !name.is_empty()).map(|name| (name, binding(m, all, name, list.0)));
    if let Some((name, Some((from, Some(Source::Let(value)))))) = local {
        // Another `let` of the name can follow.
        let same = |at: usize| binding(m, all, name, at).is_none_or(|(other, _)| other == from) && !binds(m, at);
        // The list can also have the name that the `let` reads.
        let idle = [idle, &[value]].concat();
        let looks = |at: usize| outside(at) && same(at) && !measured(at) && runs(m, t, at);
        return locals(m, (value.1, t.close)).into_iter().any(|(at, own)| own == name && looks(at)) || used_again(file, all, t, value, &idle);
    }
    // A parameter, or a name that a loop or a pattern binds.
    if field || matches!(local, Some((_, Some(_)))) {
        return true;
    }
    // `held(&mut s)` can give another list after each step of the test.
    if words(m, b"mut", list.0, list.1).into_iter().any(|at| m[..at].trim_ascii_end().ends_with(b"&")) {
        return false;
    }
    // The masked source has no text in its strings, where a space counts.
    let source = |span: Span| file.src_norm(span);
    (t.open..t.close).any(|at| {
        let starts = !is_ident(m[at]) || !is_ident(m[at - 1]) && !m[..at].trim_ascii_end().ends_with(b".");
        let end = if starts && outside(at) { repeats(m, at, &text) } else { None };
        end.is_some_and(|end| source((at, end)) == source(list) && !only_length(m, end) && runs(m, t, at))
    })
}

/// The functions and macros that the test declares around `at`: the name of each, and where it is.
fn declared_around<'a>(m: &'a [u8], t: &TestFn, at: usize) -> Vec<(&'a [u8], Span)> {
    let declared = words(m, b"fn", t.open, at).into_iter().chain(words(m, b"macro_rules", t.open, at));
    declared.filter_map(|from| item_at(m, from).map(|(name, _, _, to)| (name, (from, to)))).filter(|&(_, (_, to))| at < to).collect()
}

/// Whether the test can run the code at `at`: not in a function or a macro that it declares and does not
/// name again. The method of a trait, such as `drop`, runs without its name.
fn runs(m: &[u8], t: &TestFn, at: usize) -> bool {
    declared_around(m, t, at).into_iter().all(|(name, (from, to))| {
        let head = enclosing_open(m, from).filter(|&open| open > t.open).map_or((from, from), |open| (statement_start(m, t.open + 1, open), open));
        let of_trait = [&b"impl"[..], b"for"].iter().all(|word| !words(m, word, head.0, head.1).is_empty());
        of_trait || words(m, name, t.open, t.close).into_iter().any(|used| used < from || to < used)
    })
}

/// Whether the name at `at` is the one that a `let` binds.
fn binds(m: &[u8], at: usize) -> bool {
    let word = |text: &[u8]| text.iter().rev().take_while(|&&c| is_ident(c)).count();
    let head = m[..at].trim_ascii_end();
    let head = head.strip_suffix(b"mut").filter(|_| word(head) == "mut".len()).map_or(head, <[u8]>::trim_ascii_end);
    head.ends_with(b"let") && word(head) == "let".len()
}

/// The end of the code at `at` when it is `text`, which has no whitespace.
pub(super) fn repeats(m: &[u8], at: usize, text: &str) -> Option<usize> {
    let mut end = at;
    for &c in text.as_bytes() {
        if end > at {
            end = skip_ws(m, end);
        }
        if m.get(end) != Some(&c) {
            return None;
        }
        end += 1;
    }
    let cut = is_ident(m[end - 1]) && m.get(end).is_some_and(|&c| is_ident(c));
    (!cut).then_some(end)
}

/// Whether only the length of what ends at `at` is read there.
fn only_length(m: &[u8], at: usize) -> bool {
    [".len()", ".is_empty()"].iter().any(|read| repeats(m, skip_ws(m, at), read).is_some())
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "fill-presence").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_check_that_some_path_is_filled_is_reported() {
        for body in [
            "assert!(paths(&drawn(&mut s, &p)).iter().any(|(_, fill, _)| *fill), \"{p}: filled with the setting off\");",
            "let held = |s: &mut Session| paths(doc(s));\nassert!(held(&mut s).iter().any(|(_, fill, _)| *fill));\nset(&mut s, true);\nlet found = held(&mut s);\nassert!(found.iter().all(left_out), \"{found:?}\");",
            "assert!(leaves(&drawn(&n)).iter().any(|(_, filled, _)| *filled));",
            "assert!(leaves(&n).into_iter().any(|(_path, filled, _)| filled));",
            "assert!(leaves(&n).iter().any(|&(_, filled, ..)| filled));",
            "let shaded = leaves(&n);\nassert_eq!(shaded.len(), 3, \"{:?}\", shaded);\nassert!(shaded.iter().any(|(_, filled, _)| *filled), \"{shaded:?}\", shaded);",
            "assert!(ready() && art.leaves().iter().any(|(_, fill, _)| fill.is_some()));",
            "assert!(leaves(&n).iter().any(|(_, fill, _)| !fill.is_none()));",
            "let art = leaves(&n);\nassert!(art.iter().any(|n| n.appearance.fill().is_some()));",
            "let art = leaves(&n);\nassert!(art.iter().any(|n| n.appearance.fill().is_some_and(|f| !f.paint.is_none())));",
            "let art = leaves(&n);\nassert!(\n    art\n        .iter()\n        .any(|n| n.appearance.has_visible_fill())\n);",
            "let art = leaves(&n);\nassert!(art.iter().any(|n: &Node| !n.appearance.fill_paint().is_none()));",
            "let out = export(&n);\nassert!(out.paths.iter().any(|(_, fill, _)| *fill));",
            "assert!(leaves(&n).iter().any /* some path */ (|(_, fill, _)| *fill));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_check_of_more_than_the_fill_is_not_reported() {
        for body in [
            "assert!(leaves(&n).iter().any(|(path, fill, _)| *fill && covers(path)));",
            "assert!(leaves(&n).iter().any(|(path, fill, _)| *fill));",
            "assert!(leaves(&n).iter().any(|(_, fill, _)| *fill == blue));",
            "assert!(looks.iter().any(|(t, _, fill)| t == \"0\" && fill == \"#ff8800\"));",
            "assert!(leaves(&n).iter().filter(|(path, ..)| covers(path)).any(|(_, fill, _)| *fill));",
            "let there: Vec<_> = leaves(&n).into_iter().filter(|(path, ..)| covers(path)).collect();\nassert!(there.iter().any(|(_, fill, _)| *fill));",
            "assert!(leaves(&n).iter().filter /* the face */ (|(path, ..)| covers(path)).any(|(_, fill, _)| *fill));",
            "let there = leaves(&n).into_iter().filter_map /* the face */ (face).collect::<Vec<_>>();\nassert!(there.iter().any(|(_, fill, _)| *fill));",
            "let there = || leaves(&n).into_iter().filter /* the face */ (face).collect::<Vec<_>>();\nassert!(there().iter().any(|(_, fill, _)| *fill));",
            "assert!(leaves(&n).iter().any(|n| n.appearance.fill().is_some_and(|f| f.paint == blue)));",
            // No path is filled, or there is one without a fill.
            "assert!(!leaves(&n).iter().any(|(_, fill, _)| *fill));",
            "assert!(leaves(&n).iter().any(|(_, fill, _)| !*fill));",
            "assert!(leaves(&n).iter().any(|(_, fill, _)| fill.is_none()));",
            // The runs of a text have no shape of their own.
            "assert!(runs.iter().any(|s| !s.fill.is_none()));",
            // Another entry of the tuple.
            "assert!(leaves(&n).iter().any(|(_, stroke)| *stroke));",
            "let filled = leaves(&n).iter().any(|(_, fill, _)| *fill);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_test_that_looks_at_the_list_again_is_not_reported() {
        let asked = "assert!(art.iter().any(|(_, fill, _)| *fill));";
        assert_eq!(in_test(&format!("let art = leaves(&n);\n{asked}")), 1);
        for look in [
            "for (path, fill, _) in &art {\n    assert!(!fill || inside(path));\n}",
            "assert_eq!(art[0].0.bounds(), Some(square));",
            "assert!(art.iter().all(|(path, ..)| inside(path)));",
            "check(&art);",
            "let [(path, true, _)] = &art[..] else { panic!() };",
        ] {
            assert_eq!(in_test(&format!("let art = leaves(&n);\n{asked}\n{look}")), 0, "{look}");
            assert_eq!(in_test(&format!("let art = leaves(&n);\n{look}\n{asked}")), 0, "{look}");
        }
        assert_eq!(in_test("assert!(leaves(&n).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&leaves(&n)), square);"), 0);
        assert_eq!(in_test("assert!(leaves(&muted).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&leaves(&muted)), square);"), 0);
        assert_eq!(in_test("let out = export(&n);\nassert!(out.paths.iter().any(|(_, fill, _)| *fill));\nassert_eq!(out.bounds(), square);"), 0);
        assert_eq!(in_test(&format!("for art in arts() {{\n{asked}\n}}")), 0, "a list that a loop gives");
        // A slice, and a closure that narrows the list.
        let slice = "let art = leaves(&n);\nassert!(art[1..].iter().any(|(_, fill, _)| *fill));";
        assert_eq!(in_test(slice), 1);
        assert_eq!(in_test(&format!("{slice}\nassert_eq!(art[1].0.bounds(), Some(square));")), 0);
        let there = "let there = |art: Vec<Leaf>| art.into_iter().filter(|(path, ..)| covers(path)).collect::<Vec<_>>();";
        assert_eq!(in_test(&format!("{there}\nassert!(there(leaves(&n)).iter().any(|(_, fill, _)| *fill));")), 0);
        // The list has another name, or the expression of its `let` comes again.
        for list in ["&art", "art.clone()", "&art.clone()"] {
            let body = format!("let art = leaves(&n);\nlet list = {list};\nassert!(list.iter().any(|(_, fill, _)| *fill));");
            assert_eq!(in_test(&body), 1, "{list}");
            assert_eq!(in_test(&format!("{body}\nassert_eq!(art[0].0.bounds(), Some(square));")), 0, "{list}");
        }
        assert_eq!(in_test(&format!("let art = leaves(&n);\n{asked}\nassert_eq!(bounds(&leaves(&n)), square);")), 0);
    }

    #[test]
    fn a_look_at_another_list_or_at_the_length_does_not_count() {
        let asked = "assert!(art.iter().any(|(_, fill, _)| *fill));";
        for (body, count) in [
            (format!("let art = leaves(&a);\n{asked}\nlet art = leaves(&b);\nassert_eq!(art[0].0.bounds(), Some(square));"), 1),
            (format!("{{\nlet art = leaves(&a);\n{asked}\n}}\n{{\nlet mut art = leaves(&b);\n{asked}\n}}"), 2),
            // The second list comes from the first.
            (format!("let art = leaves(&a);\n{asked}\nlet art = outer(art);\nassert_eq!(art[0].0.bounds(), Some(square));"), 0),
            ("let out = export(&n);\nassert_eq!(out.paths.len(), 3);\nassert!(out.paths.iter().any(|(_, fill, _)| *fill));".to_owned(), 1),
            ("assert_eq!(leaves(&n).len(), 3);\nassert!(leaves(&n).iter().any(|(_, fill, _)| *fill));".to_owned(), 1),
            ("assert!(leaves(&n).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&stroke_leaves(&n)), square);".to_owned(), 1),
            ("assert!(paths(&open(\"a\")).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&paths(&open(\"b\"))), square);".to_owned(), 1),
            ("assert!(paths(&open(\"a\")).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&paths(&open(\"a\"))), square);".to_owned(), 0),
            ("assert!(leaves(&n).iter().any(|(_, fill, _)| *fill));\nfor (path, ..) in leaves( &n ) {\nassert!(inside(path));\n}".to_owned(), 0),
            // A space in a string is a part of the name of the file, and a comment is not.
            ("assert!(paths(&open(\"a b\")).iter().any(|(_, fill, _)| *fill));\nassert_eq!(bounds(&paths(&open(\"ab\"))), square);".to_owned(), 1),
            ("assert!(paths(&open(\"a\")).iter().any(|(_, fill, _)| *fill));\ncheck(&paths(&open(/* it */ \"a\")));".to_owned(), 0),
        ] {
            assert_eq!(in_test(&body), count, "{body}");
        }
    }

    #[test]
    fn a_function_in_the_test_counts_only_when_the_test_names_it() {
        let asked = "assert!(leaves(&n).iter().any(|(_, fill, _)| *fill));";
        let helper = "fn check(n: Node) {\nassert_eq!(bounds(&leaves(&n)), square);\n}";
        assert_eq!(in_test(&format!("fn check(n: Node) {{\n{asked}\n}}")), 0, "an assertion that the test does not run");
        assert_eq!(in_test(&format!("fn check(n: Node) {{\n{asked}\n}}\ncheck(shape());")), 0, "an assertion in a function that the test calls");
        assert_eq!(in_test(&format!("{helper}\n{asked}")), 1, "a look in a function that the test does not call");
        assert_eq!(in_test(&format!("{helper}\n{asked}\ncheck(n);")), 0, "a look in a function that the test calls");
        let nested = "fn check(n: Node) {\nfn inner(n: Node) {\nassert_eq!(bounds(&leaves(&n)), square);\n}\ninner(n);\n}";
        assert_eq!(in_test(&format!("{nested}\n{asked}")), 1, "nothing calls the outer function");
        assert_eq!(in_test(&format!("{nested}\n{asked}\ncheck(n);")), 0);
        // A macro of the test can read its locals.
        let list = "let art = leaves(&n);\nassert!(art.iter().any(|(_, fill, _)| *fill));";
        let shape = "macro_rules! shape {\n() => {\nassert_eq!(art[0].0.bounds(), Some(square))\n};\n}";
        assert_eq!(in_test(&format!("{list}\n{shape}")), 1);
        assert_eq!(in_test(&format!("{list}\n{shape}\nshape!();")), 0);
        let closure = "let same = || assert_eq!(art[0].0.bounds(), Some(square));\nmacro_rules! shape {\n() => {\nsame()\n};\n}\nshape!();";
        assert_eq!(in_test(&format!("{list}\n{closure}")), 0, "a closure that a macro calls");
        // `drop` runs without its name.
        let on_drop = |of: &str| {
            format!("struct Last;\nimpl {of} {{\nfn drop(&mut self) {{\nassert_eq!(bounds(&leaves(&n)), square);\n}}\n}}\nlet _last = Last;")
        };
        assert_eq!(in_test(&format!("{}\n{asked}", on_drop("Drop for Last"))), 0);
        assert_eq!(in_test(&format!("{}\n{asked}", on_drop("Last"))), 1, "a method that the test does not call");
    }

    #[test]
    fn the_hit_is_the_assertion_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet n = shape();\nassert!(leaves(&n).iter().any(|(_, fill, _)| *fill));\n}\n#[test]\nfn u() {}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "a filled path of any shape passes this check")]);
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(touches(&found[0], Some(&[3].into())), "a check of the path went from the test");
        assert!(!touches(&found[0], Some(&[7].into())), "another test");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("fill-presence") && failed.contains("its bounds"), "{failed}");
        let allowed = src.replace("assert!", "// test-lint: allow fill-presence the shape is checked in `u`\nassert!");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
