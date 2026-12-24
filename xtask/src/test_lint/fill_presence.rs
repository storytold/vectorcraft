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
//! - A list that a `filter` of the chain or of its `let` narrows.
//! - A test that uses the list for more than its length or a second such assertion: a loop over it, an
//!   entry taken from it, or a call that gets it. A list that is written as an expression counts as used
//!   when the test has the same expression again, unless it has a `&mut`, which can give another list
//!   each time.
//! - A closure passed by name, a list that a loop, a pattern or a parameter gives, and an assertion in a
//!   function that the test calls.

use super::empty_maximum::{call_end, parts, plain};
use super::flow::{Callable, Source, Span, arguments, binding, callables, locals, receiver, unborrowed};
use super::{File, Hit, PLAIN_ASSERTS, Rule, TestFn, calls_at, contains, is_ident, macro_calls, norm};

/// The names of a tuple's entry that says whether its path is filled.
const FLAGS: &[&str] = &["fill", "filled", "is_filled", "has_fill"];

/// An `.any(…)` that asks only whether an entry is filled.
struct Asked {
    /// The list, without its `iter()`.
    list: Span,
    /// From the list to the end of the `.any(…)`.
    whole: Span,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"any(") {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for t in &file.tests {
        let calls = macro_calls(m, t.open, t.close);
        let mut found = vec![];
        for a in calls.iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())) {
            let Some(&condition) = a.args.first() else { continue };
            found.extend(parts(m, condition).into_iter().filter_map(|part| Some((a.at, condition, asked(m, part)?))));
        }
        // What does not look at the filled path: these assertions and the messages of every assertion.
        let mut idle: Vec<Span> = found.iter().map(|(.., asked)| asked.whole).collect();
        for a in &calls {
            let operands = match a.name.as_str() {
                name if PLAIN_ASSERTS.contains(&name) => 1,
                "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" | "prop_assert_eq" | "prop_assert_ne" => 2,
                _ => continue,
            };
            idle.extend(a.args.iter().skip(operands));
        }
        for (at, condition, asked) in &found {
            if used_again(m, &all, t, asked.list, &idle) {
                continue;
            }
            let mut hit = file.hit(*at, Rule::FillPresence, &t.name, "a filled path of any shape passes this check".to_owned());
            hit.last = file.lines.of(condition.0 + m[condition.0..condition.1].trim_ascii_end().len());
            // A check of the filled path can go from anywhere in the test.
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
    let last = |span: Span, names: &[&str]| {
        let is_last = |(at, name, method): &(usize, String, bool)| *method && names.contains(&name.as_str()) && call_end(m, *at) == Some(span.1);
        calls_at(m, span.0, span.1).into_iter().find(is_last).map(|(at, ..)| at).filter(|&at| receiver(m, at).0 == span.0)
    };
    let any = last(whole, &["any"])?;
    let [(pipe, close)] = arguments(m, any)[..] else { return None };
    if m.get(pipe) != Some(&b'|') {
        return None;
    }
    let params = pipe + 1 + m[pipe + 1..close].iter().position(|&c| c == b'|')?;
    if !reads_only_the_fill(&norm(&m[pipe + 1..params]), &norm(&m[params + 1..close])) {
        return None;
    }
    let each = last(receiver(m, any), &["iter", "into_iter"])?;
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

/// Whether the test can check the filled path elsewhere: it uses `list` outside the `idle` code for more
/// than its length. Also when the rule cannot tell what the list holds.
fn used_again(m: &[u8], all: &[Callable], t: &TestFn, list: Span, idle: &[Span]) -> bool {
    let text = norm(&m[list.0..list.1]);
    if text.contains(".filter(") || text.contains(".filter_map(") {
        return true;
    }
    let outside = |at: usize| !idle.iter().any(|&(from, to)| from <= at && at < to);
    // A local, or a field of one.
    let root = list.0 + m[list.0..list.1].iter().take_while(|&&c| is_ident(c)).count();
    let field = m[list.0..list.1].iter().all(|&c| is_ident(c) || c == b'.' || c.is_ascii_whitespace());
    if let Some(name) = plain(m, (list.0, root)).filter(|_| field) {
        let Some((_, Some(Source::Let(value)))) = binding(m, all, name, list.0) else { return true };
        let value_text = norm(&m[value.0..value.1]);
        return value_text.contains(".filter(")
            || value_text.contains(".filter_map(")
            || locals(m, (value.1, t.close)).into_iter().any(|(at, own)| own == name && outside(at) && !measured(m, at + name.len()));
    }
    // `held(&mut s)` can give another list after each step of the test.
    !text.contains("&mut") && {
        let mut body = m[t.open..t.close].to_vec();
        for &(from, to) in idle {
            body[from - t.open..to - t.open].fill(b' ');
        }
        norm(&body).contains(&text)
    }
}

/// Whether only the length of what ends at `at` is read there.
fn measured(m: &[u8], at: usize) -> bool {
    let rest = norm(&m[at..m.len().min(at + 80)]);
    rest.starts_with(".len()") || rest.starts_with(".is_empty()")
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
        assert_eq!(in_test("let out = export(&n);\nassert!(out.paths.iter().any(|(_, fill, _)| *fill));\nassert_eq!(out.bounds(), square);"), 0);
        assert_eq!(in_test(&format!("for art in arts() {{\n{asked}\n}}")), 0, "a list that a loop gives");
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
