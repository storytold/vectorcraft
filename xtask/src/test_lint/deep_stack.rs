//! The `deep-stack` rule: a test that nests its input hundreds of levels deep and runs on whatever
//! stack its thread has.
//!
//! The stack of a test's thread comes from the test runner, and the frames that fill it are larger
//! on Windows and in a debug build. A walk that takes 9 KB a level goes 200 levels deep on a 2 MB
//! stack, so such a test can pass in the gate and end the Windows run with a stack overflow. A test
//! that runs the walk on a thread with an explicit `stack_size` gives the same answer everywhere.
//!
//! The rule reads two ways to nest: a literal that opens more than it closes, repeated in a
//! statement that repeats a closing one too (`"[".repeat(n)` and `"]".repeat(n)`), and a call with
//! the number of levels as its only argument of a function named for it (`nested_groups(300)`).
//! Openings that nothing closes are damaged input more often than a tree, and a list of nested boxes
//! (`shrinking_nest(512)`) is no tree either: neither is reported. It works the count out through
//! constants, locals, the arrays a `for` goes through, and the parameters of functions and closures
//! of the file. A count it cannot work out is not reported, and neither is one from [`ANY_STACK`]
//! up: a walk that recurses once a level overflows every test's stack there, so the test fails
//! wherever it runs.
//!
//! A test passes when it, or a function of its file that it calls, sets a `stack_size` or calls a
//! function named for the stack it gives (`on_a_small_stack`, `with_deep_stack`). It does not check
//! that every walk of the test runs there.

use super::reach::{Call, Functions};
use super::{
    File, Hit, Rule, contains, in_regions, integer_literal, is_ident, let_pattern_end, matching, norm, skip_ws, statement_end, statement_start, words,
};

/// The fewest levels that can fill a test thread's 2 MB with the largest frames met so far (9 KB).
const DEEP: i128 = 200;

/// The levels at which a recursion with the smallest frames (100 bytes) fills a 2 MB stack.
const ANY_STACK: i128 = 20_000;

/// How many names and calls a count is followed through.
const FUEL: usize = 6;

/// Elements that HTML does not close, or closes by itself: a row of them is not nested.
const UNNESTED: [&[u8]; 12] = [b"area", b"br", b"col", b"hr", b"img", b"input", b"li", b"link", b"meta", b"p", b"td", b"tr"];

type Span = (usize, usize);

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if file.tests.is_empty() || ![&b"repeat"[..], b"nest", b"deep"].iter().any(|word| contains(&file.m, word)) {
        return vec![];
    }
    let source = Source { m: &file.m, functions: Functions::of(&file.m) };
    // The place that decides the levels, and the levels.
    let mut found: Vec<(usize, i128)> = vec![];
    for call in &source.functions.calls {
        // How many levels one repetition adds.
        let each = if call.name == "repeat" && call.method {
            literal_before(file, call.at).map_or(0, depth)
        } else {
            let named = call.name.split('_').any(|word| ["nested", "deep", "deeply"].contains(&word));
            i32::from(named && !call.method && call.args.len() == 1)
        };
        let Some(&count) = call.args.first().filter(|_| each > 0 && in_regions(&file.regions, call.at)) else { continue };
        if !call.method || source.closed(file, call.at) {
            found.extend(source.counts(count, call.at, FUEL).into_iter().map(|(at, n)| (at, n.saturating_mul(each.into()))));
        }
    }
    let mut hits: Vec<Hit> = vec![];
    for (at, levels) in found.into_iter().filter(|(_, levels)| (DEEP..ANY_STACK).contains(levels)) {
        for at in source.in_tests(file, at, FUEL) {
            let Some(t) = file.tests.iter().find(|t| t.open <= at && at <= t.close) else { continue };
            if hits.iter().any(|hit| hit.test == t.name) || source.sets_stack((t.open, t.close)) {
                continue;
            }
            let mut hit = file.hit(at, Rule::DeepStack, &t.name, format!("nests {levels} levels deep on the stack its thread happens to have"));
            hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
            // A helper can be what changed.
            for (from, to) in source.functions.reached((t.open, t.close)) {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            hits.push(hit);
        }
    }
    hits
}

/// The text of the string literal that the method at `at` is called on.
fn literal_before<'a>(file: &'a File, at: usize) -> Option<&'a [u8]> {
    let before = file.m[..at].trim_ascii_end().strip_suffix(b".")?.trim_ascii_end();
    // A raw string ends in `#`s.
    let close = before.iter().rposition(|&c| c != b'#').filter(|&close| before[close] == b'"')?;
    let open = file.m[..close].iter().rposition(|&c| c == b'"')?;
    Some(&file.src[open + 1..close])
}

/// How many brackets and XML elements `text` leaves open, or below 0, closes.
fn depth(text: &[u8]) -> i32 {
    let (mut brackets, mut elements) = (0, 0);
    for (i, &c) in text.iter().enumerate() {
        match c {
            // `\u{` is a character, not a block.
            b'{' if text[..i].ends_with(b"\\u") => {}
            b'(' | b'[' | b'{' => brackets += 1,
            b')' | b']' | b'}' => brackets -= 1,
            b'<' => {
                let Some(end) = text[i..].iter().position(|&c| c == b'>').map(|p| i + p) else { continue };
                let name: Vec<u8> = text[i + 1..end].iter().copied().take_while(|&c| is_ident(c) || c == b':').collect();
                if text[i + 1] == b'/' {
                    elements -= 1;
                } else if name.first().is_some_and(u8::is_ascii_alphabetic) && text[end - 1] != b'/' && !UNNESTED.contains(&&name[..]) {
                    elements += 1;
                }
            }
            _ => {}
        }
    }
    if elements == 0 { brackets } else { elements }
}

struct Source<'a> {
    m: &'a [u8],
    functions: Functions,
}

impl Source<'_> {
    /// Whether the statement that holds the `repeat` at `at` repeats a literal that closes something.
    fn closed(&self, file: &File, at: usize) -> bool {
        let start = statement_start(self.m, 0, at);
        // The last statement of a block ends with it.
        let block = super::enclosing_open(self.m, start).and_then(|open| matching(self.m, open)).unwrap_or(self.m.len());
        let calls = self.functions.calls_in((start, statement_end(self.m, start).min(block)));
        calls.iter().any(|call| call.name == "repeat" && literal_before(file, call.at).is_some_and(|text| depth(text) < 0))
    }

    /// The values the count at `span` can have, each with the place that decides it: `at`, or the
    /// call that passes the count to the function or closure `at` is in.
    fn counts(&self, span: Span, at: usize, fuel: usize) -> Vec<(usize, i128)> {
        let text = norm(&self.m[span.0..span.1]);
        if let Some(count) = evaluate(&text, &|name| self.named(name, at, fuel)) {
            return vec![(at, count)];
        }
        let (Some(fuel), Some(f)) = (fuel.checked_sub(1), self.functions.around(at)) else { return vec![] };
        // One parameter of the function decides the count.
        let mut found = vec![];
        for (i, param) in f.params.iter().enumerate() {
            if evaluate(&text, &|name| if name == param { Some(1) } else { self.named(name, at, fuel) }).is_none() {
                continue;
            }
            for Call { at: call, args, .. } in self.functions.callers(f) {
                let Some(&arg) = args.get(i) else { continue };
                for (place, value) in self.counts(arg, *call, fuel) {
                    let count = evaluate(&text, &|name| if name == param { Some(value) } else { self.named(name, at, fuel) });
                    found.extend(count.map(|count| (place, count)));
                }
            }
        }
        found
    }

    /// The number `name` stands for at `at`: a constant of the file, a local, or the largest number
    /// below [`ANY_STACK`] of the array that a `for` around `at` goes through.
    fn named(&self, name: &str, at: usize, fuel: usize) -> Option<i128> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.m;
        let value = |from: usize, to: usize, at: usize| evaluate(&norm(&m[from..to]), &|name| self.named(name, at, fuel));
        // The nearest one before `at` whose block holds it.
        let bound = |p: &usize| super::enclosing_open(m, *p).is_none_or(|open| matching(m, open).is_some_and(|close| at < close));
        for p in words(m, name.as_bytes(), 0, at).into_iter().rev() {
            let before = m[..p].trim_ascii_end();
            let keyword = |word: &[u8]| before.ends_with(word) && !before[..before.len() - word.len()].last().is_some_and(|&c| is_ident(c));
            let after = skip_ws(m, p + name.len());
            if keyword(b"let") && matches!(m.get(after), Some(b'=' | b':')) && bound(&p) {
                let eq = let_pattern_end(m, p);
                if m.get(eq) != Some(&b'=') {
                    return None;
                }
                return value(eq + 1, statement_end(m, eq), p);
            }
            if keyword(b"for") && m[after..].starts_with(b"in ") {
                let list = skip_ws(m, after + 2);
                let Some(end) = matching(m, list).filter(|_| m[list] == b'[') else { continue };
                let open = skip_ws(m, end + 1);
                if m.get(open) == Some(&b'{') && open < at && matching(m, open).is_some_and(|close| at < close) {
                    let values: Vec<i128> = super::split_args(m, list + 1, end).into_iter().filter_map(|(a, b)| value(a, b, p)).collect();
                    // One that overflows every stack does not hide a smaller one.
                    return values.iter().copied().filter(|&n| n < ANY_STACK).max().or(values.into_iter().max());
                }
            }
        }
        if self.functions.around(at).is_some_and(|f| f.params.iter().any(|param| param == name)) {
            return None;
        }
        words(m, b"const", 0, m.len()).into_iter().find_map(|p| {
            let start = skip_ws(m, p + "const".len());
            let end = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
            let eq = let_pattern_end(m, end);
            (&m[start..end] == name.as_bytes() && m.get(eq) == Some(&b'=')).then(|| value(eq + 1, statement_end(m, eq), eq))?
        })
    }

    /// `at` when a test holds it, else the calls in tests that lead to the function it is in.
    fn in_tests(&self, file: &File, at: usize, fuel: usize) -> Vec<usize> {
        if file.tests.iter().any(|t| t.open <= at && at <= t.close) {
            return vec![at];
        }
        let (Some(fuel), Some(f)) = (fuel.checked_sub(1), self.functions.around(at)) else { return vec![] };
        self.functions.callers(f).flat_map(|call| self.in_tests(file, call.at, fuel)).collect()
    }

    /// Whether the code at `test`, or a function of the file it calls, gives a thread its stack.
    fn sets_stack(&self, test: Span) -> bool {
        self.functions.reached(test).into_iter().any(|body| {
            self.functions.calls_in(body).iter().any(|call| {
                let starts = ["on_", "in_", "with_"].iter().any(|start| call.name.starts_with(start));
                call.name == "stack_size" || (starts && call.name.split('_').any(|word| word == "stack"))
            })
        })
    }
}

/// The value of an integer expression without whitespace. `named` gives the value of a name.
fn evaluate(text: &str, named: &dyn Fn(&str) -> Option<i128>) -> Option<i128> {
    let text = ["asusize", "asu32", "asu64"].iter().find_map(|cast| text.strip_suffix(cast)).unwrap_or(text);
    if text.starts_with('(') && matching(text.as_bytes(), 0) == Some(text.len() - 1) {
        return evaluate(&text[1..text.len() - 1], named);
    }
    if let Some(value) = integer_literal(text) {
        return Some(value);
    }
    // The operator that binds least, the last one of its kind.
    for operators in [&["<<"][..], &["+", "-"], &["*", "/"]] {
        let last = operators.iter().filter_map(|op| Some((*super::top_level_at(text, op).last()?, *op))).max();
        let Some((at, op)) = last.filter(|&(at, _)| at > 0) else { continue };
        let (a, b) = (evaluate(&text[..at], named)?, evaluate(&text[at + op.len()..], named)?);
        return match op {
            "<<" => a.checked_mul(1i128.checked_shl(u32::try_from(b).ok()?)?),
            "+" => a.checked_add(b),
            "-" => a.checked_sub(b),
            "*" => a.checked_mul(b),
            _ => a.checked_div(b),
        };
    }
    (!text.is_empty() && text.bytes().all(is_ident)).then(|| named(text))?
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{depth, evaluate};

    /// The line and note of each `deep-stack` hit of `src`.
    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "deep-stack").map(|h| (h.line, h.note)).collect()
    }

    /// How many hits a test with `body` has.
    fn in_test(body: &str) -> usize {
        found(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    /// The test that overflowed the stack in the Windows run only.
    #[test]
    fn eps_files_nested_300_deep_are_found_and_pass_on_a_stack_of_their_own() {
        let src = "#[test]\nfn placed_eps_files_included_300_deep_open() {\n    write(&path, vectorcraft_testkit::ai::nested_included_eps(300).as_bytes());\n    \
                   let mut s = session();\n    open(&mut s, &path);\n    assert_eq!(placed(&s), 1);\n}\n";
        assert_eq!(found(src), [(3, "nests 300 levels deep on the stack its thread happens to have".to_owned())]);
        let on = |helper: &str| src.replace("open(&mut s, &path);", helper);
        assert!(found(&on("std::thread::Builder::new().stack_size(1 << 20).spawn(|| open(&mut s, &path)).unwrap();")).is_empty());
        assert!(found(&on("vectorcraft_testkit::on_a_small_stack(|| open(&mut s, &path));")).is_empty());
        let helper = "fn small(f: impl FnOnce()) { std::thread::Builder::new().stack_size(1 << 20).spawn(f).unwrap(); }\n";
        assert!(found(&format!("{helper}{}", on("small(|| open(&mut s, &path));"))).is_empty(), "a helper of the file sets it");
        assert_eq!(found(&on("operand_stack(&s);")).len(), 1, "a name that only mentions a stack");
    }

    #[test]
    fn every_way_to_write_the_count_is_read() {
        for deep in [
            "read(\"[\".repeat(200) + &\"]\".repeat(200));",
            "read(\"<g class='a'>\".repeat(300) + &\"</g>\".repeat(300));",
            // Two levels each time.
            "read(r#\"{\"a\":[\"#.repeat(100) + &\"]}\".repeat(100));",
            "read(\"(\".repeat(1 << 10) + &\")\".repeat(1 << 10));",
            "const N: usize = 50 * 10;\nread(\"[\".repeat(N) + &\"]\".repeat(N));",
            "let n = 2 * (100 + 50);\nread(\"[\".repeat(n) + &\"]\".repeat(n));",
            "for n in [10, 300] {\n    read(\"[\".repeat(n) + &\"]\".repeat(n));\n}",
            "for n in [300, 20_000] {\n    read(\"[\".repeat(n) + &\"]\".repeat(n));\n}",
            "let nest = |n: usize| \"[\".repeat(n) + &\"]\".repeat(n);\nread(nest(10));\nread(nest(300));",
            "let (open, close) = (\"<g>\".repeat(300), \"</g>\".repeat(300));",
            "read(&deep(300));",
        ] {
            assert_eq!(in_test(deep), 1, "{deep}");
        }
        for fine in [
            "read(\"[\".repeat(199) + &\"]\".repeat(199));",
            "read(\"[(\".repeat(99) + &\")]\".repeat(99));",
            // A recursive walk of these fails on every stack.
            "read(\"[\".repeat(20_000) + &\"]\".repeat(20_000));",
            // Nothing closes these.
            "read(\"[\".repeat(300));\nread(\"]\".repeat(300));",
            "read(\"<80> \".repeat(300) + &\"</80>\".repeat(300));",
            "read(\"[]\".repeat(300) + &\"]\".repeat(300));",
            "read(\"<g></g>\".repeat(300) + &\"</g>\".repeat(300));",
            "read(\"<br>\".repeat(300) + &\"</br>\".repeat(300));",
            "read(\"a\".repeat(300) + &\")\".repeat(300));",
            "read(\"\\\\u{\".repeat(300) + &\"}\".repeat(300));",
            "read(\"[\".repeat(MAX_DEPTH) + &\"]\".repeat(MAX_DEPTH));",
            "for n in [10, 100] {\n    read(\"[\".repeat(n) + &\"]\".repeat(n));\n}\nlet n = 300;",
            "let nest = |n: usize| \"[\".repeat(n) + &\"]\".repeat(n);\nread(nest(10));",
            "read(&nested_discs(240, tan));",
            "sweep(&shrinking_nest(512));",
            "deepen(300);",
            "let n: usize;\nn = 10;\nread(\"[\".repeat(n) + &\"]\".repeat(n));",
        ] {
            assert_eq!(in_test(fine), 0, "{fine}");
        }
    }

    /// The call in the test passes the count, through as many helpers as there are.
    #[test]
    fn a_helper_of_the_file_that_nests_reports_the_test_that_gives_the_count() {
        let helpers = "fn wrapped(tag: &str, n: usize) -> String { format!(\"{}{tag}{}\", \"<g>\".repeat(2 * n), \"</g>\".repeat(2 * n)) }\nfn art(n: usize) -> String { wrapped(\"x\", n) }\n";
        let test = |n: usize| format!("{helpers}#[test]\nfn t() {{\n    assert!(read(&art({n})).is_ok());\n}}\n");
        assert_eq!(found(&test(100)), [(5, "nests 200 levels deep on the stack its thread happens to have".to_owned())]);
        assert!(found(&test(99)).is_empty());
        let hits = lint_file("crates/x/src/tests.rs", &test(100), &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "deep-stack").unwrap();
        assert!(touches(hit, Some(&[2].into())), "a changed helper between the test and the nesting");
        let fixed =
            "fn art() -> String { \"<g>\".repeat(300) + &\"</g>\".repeat(300) }\n#[test]\nfn a() { read(&art()) }\n#[test]\nfn b() { read(\"\") }\n";
        assert_eq!(found(fixed).iter().map(|h| h.0).collect::<Vec<_>>(), [3], "only the test that uses it");
        let hits = lint_file("crates/x/src/tests.rs", fixed, &Ctx::default());
        assert!(touches(hits.iter().find(|h| h.rule.id() == "deep-stack").unwrap(), Some(&[1].into())), "a changed helper");
    }

    #[test]
    fn shipped_code_is_not_read_and_one_test_has_one_hit() {
        let shipped = "pub fn f() -> String { \"[\".repeat(300) + &\"]\".repeat(300) }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert_eq!(super::g(), 1) }\n}\n";
        assert_eq!(lint_file("crates/x/src/lib.rs", shipped, &Ctx::default()).len(), 0);
        assert_eq!(in_test("read(\"[\".repeat(300) + &\"]\".repeat(300));\nread(nested(400));"), 1);
    }

    #[test]
    fn a_change_anywhere_in_the_test_counts_and_a_reason_allows_it() {
        let src = "#[test]\nfn t() {\n    let x = 1;\n    assert!(read(\"[\".repeat(300) + &\"]\".repeat(300)));\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "deep-stack").unwrap();
        assert!(touches(hit, Some(&[3].into())), "a changed line above the literal");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("deep-stack") && failed.contains("stack_size"), "{failed}");
        let allowed = src.replace("    assert!", "    // test-lint: allow deep-stack the reader keeps its own list of open brackets\n    assert!");
        assert!(found(&allowed).is_empty());
    }

    #[test]
    fn literals_that_stay_open_and_sums_are_read() {
        for open in ["(", "a[", "<g>", "<a:b c='1'>", "{\"k\":", "<w:sdt><w:sdtContent>", "()("] {
            assert!(depth(open.as_bytes()) > 0, "{open}");
        }
        for closes in [")", "</a>", "]}", "</w:sdtContent></w:sdt>"] {
            assert!(depth(closes.as_bytes()) < 0, "{closes}");
        }
        for even in ["", "()", "<a/>", "a < b", "<p>", "<80> ", "\\u{"] {
            assert_eq!(depth(even.as_bytes()), 0, "{even}");
        }
        let named = |name: &str| (name == "N").then_some(7);
        for (text, value) in [("10-2-3", 5), ("2*N+1", 15), ("1<<2+1", 8), ("(N+1)/2", 4), ("Nasusize", 7), ("1_000usize", 1000)] {
            assert_eq!(evaluate(text, &named), Some(value), "{text}");
        }
        for unknown in ["M", "N.min(3)", "1<<200", "N/0", ""] {
            assert_eq!(evaluate(unknown, &named), None, "{unknown}");
        }
    }
}
