//! The `dropped-parse` rule: a list of parsed values that leaves out what it cannot read.
//!
//! `text.split(' ').filter_map(|t| t.parse().ok())` gives the numbers of a text that a test reads
//! back. A value that the code under test wrote wrong, such as `NaN,` or `12pt`, is then not in the
//! list, and an assertion about the values that are left passes. Leave out what is no value by what it
//! is (an empty part, another operator), and `unwrap` the parse of each value.
//!
//! In test code, the rule reads the closure or the function of the file that a `filter_map` or a
//! `flat_map` gets. It reports a `parse`, `from_str` or `from_str_radix` whose `ok()` is the value of
//! the closure, also inside an `and_then`, an `if` or a `match` and after a `map` or a `filter`, or is
//! followed by `?`, and a `flat_map` that gives the `Result` itself. It does not report a parse that
//! gets another value (`.ok().unwrap_or(0)`), or a `find_map`, whose result the test uses.

use std::cell::OnceCell;
use std::collections::BTreeSet;

use super::flow::{Callable, Span, arguments, callables, called};
use super::{
    File, Hit, Rule, calls_at, closure_body_start, closure_params_end, contains, enclosing_open, in_regions, is_ident, matching, norm,
    skip_turbofish, skip_ws,
};

const PARSERS: &[&str] = &["parse", "from_str", "from_str_radix"];

/// The methods of an `Option` that give `None` for `None`.
const KEEPS_NONE: &[&str] = &["and_then", "cloned", "copied", "filter", "inspect", "map", "zip"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"parse") && !contains(m, b"from_str") {
        return vec![];
    }
    let functions = OnceCell::new();
    let mut seen = BTreeSet::new();
    let mut hits = vec![];
    // The last call first: a list inside another one has the parse for itself.
    for (at, name, method) in calls_at(m, 0, m.len()).into_iter().rev() {
        let flat = name == "flat_map";
        if !method || !(flat || name == "filter_map") || !in_regions(&file.regions, at) {
            continue;
        }
        let [argument] = arguments(m, at)[..] else { continue };
        let passed = norm(&m[argument.0..argument.1]);
        let named = passed.bytes().all(is_ident);
        let found = if flat && passed.starts_with("str::parse") {
            Some(argument.0)
        } else if named {
            let all = functions.get_or_init(|| callables(m));
            called(file, all, &passed, skip_ws(m, argument.0)).into_iter().find_map(|i| dropped(m, body(m, &all[i]), flat))
        } else {
            closure_value(m, argument).and_then(|value| dropped(m, value, flat))
        };
        // Two lists can get the same function, and each leaves values out.
        let Some(parse) = found.filter(|&parse| named || seen.insert(parse)) else { continue };
        let mut hit = file.hit(at, Rule::DroppedParse, file.test_at(at), format!("`{name}` leaves out a value that does not parse"));
        if named {
            hit.gates.push(file.lines.of(parse));
        } else {
            hit.last = file.lines.of(parse);
        }
        hits.push(hit);
    }
    hits
}

/// The body of the function or the named closure, without the braces around it.
fn body(m: &[u8], callable: &Callable) -> Span {
    let (open, close) = callable.body;
    if callable.scope.is_some() { block(m, closure_body_start(m, open, close + 1), close + 1) } else { (open + 1, close) }
}

/// The body of the closure that the argument is, without the braces around it.
fn closure_value(m: &[u8], (from, to): Span) -> Option<Span> {
    let from = skip_ws(m, from);
    let pipe = if m[from..to].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
    let close = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|')?;
    Some(block(m, closure_body_start(m, close, to), to))
}

/// The inside of the block at `from`, or `from..to` when there is none.
fn block(m: &[u8], from: usize, to: usize) -> Span {
    match matching(m, from).filter(|_| m[from] == b'{') {
        Some(close) if skip_ws(m, close + 1) >= to => (from + 1, close),
        _ => (from, to),
    }
}

/// Where the body parses a value whose failure leaves the item out.
fn dropped(m: &[u8], (from, to): Span, flat: bool) -> Option<usize> {
    calls_at(m, from, to).into_iter().find_map(|(at, name, method)| {
        let after = PARSERS.contains(&name.as_str()).then(|| call_end(m, at, &name))??;
        let after = skip_ws(m, after);
        let value = match chained(m, after, to) {
            Some((ok, "ok")) => call_end(m, ok, "ok")?,
            // The items of the `Result`. A function named `parse` can give a list.
            _ if flat && (method || name != "parse") => after,
            _ => return None,
        };
        lost(m, (from, to), value).then_some(at)
    })
}

/// Whether the value that ends just before `next` leaves the item out when it is `None`: it is the
/// value of the closure whose body is `span`, or is followed by `?`.
fn lost(m: &[u8], (from, to): Span, next: usize) -> bool {
    let mut next = skip_ws(m, next);
    while next < to {
        let open = enclosing_open(m, next).filter(|&open| open >= from);
        next = match (m[next], open) {
            (b'?', _) => return true,
            // The end of a closure that `and_then` gets gives its value on.
            (b')', Some(open)) if m[..open].trim_ascii_end().ends_with(b"and_then") => next + 1,
            (b'}', Some(_)) => {
                let mut end = next;
                while let Some(open) = else_block(m, end) {
                    let Some(close) = matching(m, open) else { return false };
                    end = close;
                }
                end + 1
            }
            // The end of a match arm.
            (b',', Some(open)) if m[open] == b'{' => match matching(m, open) {
                Some(close) => close + 1,
                None => return false,
            },
            (b';', _) => {
                let start = m[..next].iter().rposition(|c| matches!(c, b';' | b'{' | b'}')).map_or(from, |j| j + 1);
                return m[start.max(from)..next].trim_ascii_start().starts_with(b"return ");
            }
            (b'.', _) => match chained(m, next, to).filter(|(_, name)| KEEPS_NONE.contains(name)).and_then(|(at, name)| call_end(m, at, name)) {
                Some(end) => end,
                None => return false,
            },
            _ => return false,
        };
        next = skip_ws(m, next);
    }
    true
}

/// The method called on the value that ends just before the `.` at `dot`.
fn chained(m: &[u8], dot: usize, to: usize) -> Option<(usize, &str)> {
    if dot >= to || m[dot] != b'.' {
        return None;
    }
    let at = skip_ws(m, dot + 1);
    let len = m[at..to].iter().take_while(|&&c| is_ident(c)).count();
    std::str::from_utf8(&m[at..at + len]).ok().map(|name| (at, name))
}

/// The brace of the `else` or `else if` block after the `}` at `close`.
fn else_block(m: &[u8], close: usize) -> Option<usize> {
    let at = skip_ws(m, close + 1);
    m[at..].starts_with(b"else").then(|| m[at..].iter().position(|&c| c == b'{').map(|j| at + j))?
}

/// Just past the `)` of the call whose name starts at `at`.
fn call_end(m: &[u8], at: usize, name: &str) -> Option<usize> {
    let open = skip_turbofish(m, skip_ws(m, at + name.len()));
    matching(m, open).map(|close| close + 1)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-parse").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_list_without_the_values_that_do_not_parse_is_reported() {
        for body in [
            "let v: Vec<f64> = s.split(' ').filter_map(|t| t.parse().ok()).collect();",
            "let v = s.split(' ').filter_map(|t| t.trim().parse::<f64>().ok()).max();",
            "let v: Vec<f64> = s.lines().filter_map(|l| l.split(' ').next()?.parse().ok()).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| {\n    let t = l.split(' ').next()?;\n    t.parse().ok()\n}).collect();",
            "let v: Vec<_> = s.lines().filter_map(|l| Some((l.parse::<u32>().ok()?, l))).collect();",
            "let v: Vec<_> = s.lines().filter_map(|l| {\n    let n: u32 = l.parse().ok()?;\n    Some(n + 1)\n}).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| l.split('=').nth(1).and_then(|t| t.parse().ok())).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| l.split('=').nth(1).and_then(|t| {\n    let t = t.trim();\n    t.parse().ok()\n})).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| if l.starts_with('n') { l[1..].parse().ok() } else if l.is_empty() { Some(0.0) } else { None }).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| match l.get(1..) {\n    Some(t) => t.parse().ok(),\n    None => Some(0.0),\n}).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| {\n    if !l.is_empty() {\n        return l.parse().ok();\n    }\n    Some(0.0)\n}).collect();",
            "let v: Vec<f64> = s.split(' ').filter_map(|t| t.parse::<f64>().ok().filter(|v| v.is_finite())).collect();",
            "let v: Vec<f64> = s.split(' ').filter_map(|t| t.parse::<f64>().ok().map(|v| v * 2.0)).collect();",
            "let v: Vec<Value> = s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();",
            "let v: Vec<u8> = s.split(' ').filter_map(|t| u8::from_str_radix(t, 16).ok()).collect();",
            "let v: Vec<f64> = s.split(' ').flat_map(|t| t.parse()).collect();",
            "let v: Vec<f64> = s.split(' ').flat_map(str::parse::<f64>).collect();",
            "let v: Vec<f64> = s.lines().flat_map(|l| l.split(' ').filter_map(|t| t.parse().ok())).collect();",
            "let size = |l: &str| l.strip_prefix(\"n \")?.parse::<usize>().ok();\nlet v: Vec<usize> = s.lines().filter_map(size).collect();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        let helper = "fn numbers(s: &str) -> Vec<f64> {\n    s.split(' ').filter_map(number).collect()\n}\nfn number(t: &str) -> Option<f64> {\n    t.parse().ok()\n}\n";
        assert_eq!(hits(helper).iter().map(|h| (h.line, h.gates.clone())).collect::<Vec<_>>(), [(2, vec![5])], "a helper of the tests");
    }

    #[test]
    fn a_parse_that_fails_the_test_or_gives_another_value_is_not_reported() {
        for body in [
            "let v: Vec<f64> = s.split(' ').map(|t| t.parse().unwrap()).collect();",
            "let v: Vec<f64> = s.split(' ').filter_map(|t| Some(t.strip_prefix('x')?.parse().unwrap())).collect();",
            "let v: Option<Vec<f64>> = s.split(' ').map(|t| t.parse().ok()).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| l.get(1..).map(|t| t.parse().ok().unwrap_or(0.0))).collect();",
            "let v: Vec<f64> = s.lines().filter_map(|l| Some(l.parse::<f64>().ok().map(|v| v * 2.0).unwrap_or(0.0))).collect();",
            "let v: Vec<_> = s.lines().filter_map(|l| {\n    let n: Option<f64> = l.parse().ok();\n    assert!(n.is_some(), \"{l}\");\n    n\n}).collect();",
            "let v: Vec<Token> = s.lines().flat_map(|l| parse(l)).collect();",
            "let v: f64 = s.split(' ').find_map(|t| t.parse().ok()).unwrap();",
            "let v: Vec<_> = s.lines().filter_map(|l| render(l).ok()).collect();",
            "let v: Vec<_> = s.lines().filter(|l| l.parse::<f64>().is_ok()).collect();",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let shipped = "pub fn sizes(s: &str) -> Vec<f64> {\n    s.split(' ').filter_map(|t| t.parse().ok()).collect()\n}\n";
        let found = lint_file("crates/x/src/sizes.rs", shipped, &Ctx::default());
        assert!(found.is_empty(), "code that ships: {found:?}");
    }

    #[test]
    fn the_hit_covers_the_parse_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet v: Vec<f64> = s\n    .lines()\n    .filter_map(|l| {\n        l.parse().ok()\n    })\n    .collect();\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(5, "t", "`filter_map` leaves out a value that does not parse")]);
        assert!(touches(&found[0], Some(&[6].into())), "the parse");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-parse") && failed.contains("unwrap"), "{failed}");
        let allowed = src.replace("    .filter_map(", "    // test-lint: allow dropped-parse the lines between are prose\n    .filter_map(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
