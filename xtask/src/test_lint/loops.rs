//! The loops of a file, for the rules about code that takes too long on a large input.

use super::flow::Span;
use super::{
    File, after_let, blank, bound_at, cfg_expr_value, cfg_spans_of, enclosing_open, int_literal, is_ident, is_test_file, let_binding,
    let_pattern_end, loop_open, matching, norm, norm_words, pattern_names, skip_ws, split_args, statement_end, words,
};

/// A `for`, `while` or `loop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Loop {
    /// Its keyword.
    pub(super) start: usize,
    /// The braces of its body.
    pub(super) open: usize,
    pub(super) close: usize,
    /// It is a `for`, whose head runs once.
    counted: bool,
}

/// The methods that give as many items as the list has.
const SAME_LENGTH: &[&str] = &[".iter()", ".iter_mut()", ".into_iter()", ".enumerate()", ".rev()", ".copied()", ".cloned()"];

impl Loop {
    /// Whether the code at `at` runs on every pass.
    pub(super) fn repeats(&self, at: usize) -> bool {
        (if self.counted { self.open } else { self.start }) < at && at < self.close
    }

    /// The code that runs on every pass.
    pub(super) fn repeated(&self) -> Span {
        (if self.counted { self.open } else { self.start }, self.close)
    }

    /// Whether each pass has a `name` of its own at `at`: the loop's pattern or a `let` in its body
    /// binds it.
    pub(super) fn binds(&self, m: &[u8], name: &str, at: usize) -> bool {
        let head = norm_words(&m[self.start..self.open]);
        let pattern = match self.over(m) {
            Some(over) => Some(norm_words(&m[self.start + "for".len()..over - "in".len()])),
            // `while let Some(row) = rows.next()`: the pattern ends at the `=`.
            None => head.strip_prefix("while ").and_then(after_let).and_then(|h| h.split_once('=')).map(|(p, _)| p.to_owned()),
        };
        pattern.is_some_and(|p| pattern_names(&p).any(|n| n == name))
            || (self.open < at && bound_at(&m[self.open + 1..self.close], name.as_bytes(), at - self.open - 1))
    }

    /// Whether each pass has a list `name` of its own at `at`. `let rows = &mut sheet.rows;` borrows
    /// the list of `sheet`, so that pass has one of its own only when it has its own `sheet`.
    pub(super) fn starts_afresh(&self, m: &[u8], name: &str, at: usize) -> bool {
        if !self.binds(m, name, at) {
            return false;
        }
        let body = self.open + 1;
        let Some(binding) = at.checked_sub(body).and_then(|at| let_binding(&m[body..self.close], name.as_bytes(), at)) else { return true };
        let eq = let_pattern_end(m, body + binding);
        let value = norm(&m[eq..statement_end(m, eq).max(eq)]);
        let Some(place) = value.strip_prefix("=&mut").or_else(|| value.strip_prefix("=&")) else { return true };
        if !place.bytes().all(|c| is_ident(c) || c == b'.') {
            return true;
        }
        self.starts_afresh(m, place.split('.').next().unwrap_or_default(), body + binding)
    }

    /// The label in front of the loop: `rows` of `'rows: for row in rows {`.
    pub(super) fn label<'a>(&self, m: &'a [u8]) -> Option<&'a [u8]> {
        label_before(m, self.start)
    }

    /// Just past the `in` of a `for`.
    pub(super) fn over(&self, m: &[u8]) -> Option<usize> {
        self.counted.then(|| list_start(m, self.start + "for".len())).flatten()
    }

    /// Whether the code says how often the loop runs: a `for` over an array or a range written out,
    /// or over a constant.
    pub(super) fn is_fixed(&self, m: &[u8]) -> bool {
        let Some(over) = self.over(m) else { return false };
        let over = norm_words(&m[over..self.open]);
        let mut over = over.trim_start_matches('&');
        while let Some(list) = SAME_LENGTH.iter().find_map(|method| over.strip_suffix(method)) {
            over = list;
        }
        let over = over.strip_prefix('(').and_then(|o| o.strip_suffix(')')).unwrap_or(over);
        // `[a, b]`, but not `[a].into_iter().chain(items)`.
        if over.starts_with('[') {
            return matching(over.as_bytes(), 0) == Some(over.len() - 1);
        }
        over.split_once("..").map_or_else(|| constant(over), |(from, to)| constant(from) && constant(to.trim_start_matches('=')))
    }

    /// Whether the code says that the loop has no second pass: a `for` over `0..1`, `[first]`, `[0; 1]` or
    /// `rows.iter().take(1)`.
    pub(super) fn is_single(&self, m: &[u8]) -> bool {
        let Some(over) = self.over(m) else { return false };
        let over = norm(&m[over..self.open]);
        let mut over = over.trim_start_matches('&');
        while let Some(list) = SAME_LENGTH.iter().find_map(|method| over.strip_suffix(method)) {
            over = list;
        }
        let at_most_one = |count: &str| int_literal(count).is_some_and(|count| count <= 1);
        if over.strip_suffix(')').and_then(|head| head.rsplit_once(".take(")).is_some_and(|(_, count)| at_most_one(count)) {
            return true;
        }
        let over = over.strip_prefix('(').and_then(|o| o.strip_suffix(')')).unwrap_or(over);
        let list = over.as_bytes();
        if over.starts_with('[') {
            let Some(close) = matching(list, 0).filter(|&close| close == list.len() - 1) else { return false };
            let count = (1..close).rfind(|&at| list[at] == b';' && enclosing_open(list, at) == Some(0));
            return count.map_or_else(|| split_args(list, 1, close).len() <= 1, |at| at_most_one(&over[at + 1..close]));
        }
        let Some((from, to)) = over.split_once("..") else { return false };
        // `0..=0` has one pass, as `0..1` has.
        let (to, most) = to.strip_prefix('=').map_or((to, 1), |to| (to, 0));
        int_literal(from).zip(int_literal(to)).is_some_and(|(from, to)| to.saturating_sub(from) <= most)
    }
}

/// Whether `s` is a number or the name of a constant: `64`, `SavedView::MAX`.
pub(super) fn constant(s: &str) -> bool {
    let name = s.rsplit("::").next().unwrap_or_default();
    !name.is_empty() && name.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The loops of `m`, in the order of their keywords.
pub(super) fn loops(m: &[u8]) -> Vec<Loop> {
    let mut out = vec![];
    for keyword in [&b"for"[..], b"while", b"loop"] {
        for start in words(m, keyword, 0, m.len()) {
            let head = start + keyword.len();
            let open = match keyword {
                b"for" => list_start(m, head).and_then(|list| loop_open(m, list, m.len())),
                b"while" => checked_open(m, head),
                _ => Some(skip_ws(m, head)),
            };
            if let Some(open) = open
                && m.get(open) == Some(&b'{')
                && let Some(close) = matching(m, open)
            {
                out.push(Loop { start, open, close, counted: keyword == b"for" });
            }
        }
    }
    out.sort_by_key(|l| l.start);
    out
}

/// Just past the `in` after the pattern at `from`: `Row { name, .. }` in `for Row { name, .. } in rows`.
/// `None` when no loop starts there, as in `impl Case for Kit {` and `for<'a> Fn(&'a str)`.
fn list_start(m: &[u8], from: usize) -> Option<usize> {
    let mut i = skip_ws(m, from);
    loop {
        match m.get(i)? {
            b'(' | b'[' => i = matching(m, i)? + 1,
            b'{' => {
                i = skip_ws(m, matching(m, i)? + 1);
                if m.get(i) != Some(&b'|') && !is_word(m, i, b"in") {
                    return None;
                }
            }
            b'<' | b';' | b'=' | b')' | b']' | b'}' => return None,
            _ if is_word(m, i, b"in") => return Some(i + "in".len()),
            _ => i += 1,
        }
    }
}

/// The brace of the body of the `while` or `if` whose condition starts at `from`. The braces in the
/// pattern of a `let` are not it.
pub(super) fn checked_open(m: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    loop {
        match m.get(i)? {
            b'{' => return Some(i),
            b'(' | b'[' => i = matching(m, i)? + 1,
            b';' => return None,
            _ if is_word(m, i, b"let") => i = let_pattern_end(m, i),
            _ => i += 1,
        }
    }
}

/// Whether the word `word` is at `at`.
pub(super) fn is_word(m: &[u8], at: usize, word: &[u8]) -> bool {
    m.get(at..).is_some_and(|rest| rest.starts_with(word))
        && !m[..at].last().copied().is_some_and(is_ident)
        && !m.get(at + word.len()).copied().is_some_and(is_ident)
}

/// Whether the `cfg` predicate `pred` holds in no build without `test`.
pub(super) fn test_only(pred: &str) -> bool {
    cfg_expr_value(pred, &|atom| (atom == "test").then_some(false)) == Some(false)
}

/// The masked code of `file` that is part of the app or a library, with spaces for its tests and for
/// what a `cfg` keeps to test builds. `None` for a test file, an example, a fuzz target, a build
/// script, `xtask` and a module that `module_cfgs`, which it inherits, keep to test builds.
pub(super) fn shipped(file: &File, module_cfgs: &[String]) -> Option<Vec<u8>> {
    let path = file.path;
    // `crates/x/build.rs` is a build script, and `crates/x/src/import/build.rs` is a module.
    let script = path.ends_with("/build.rs") && !path.contains("/src/");
    let tool = script || path.starts_with("xtask/") || path.split('/').any(|d| d == "examples" || d == "fuzz");
    if tool || is_test_file(path) || module_cfgs.iter().any(|pred| test_only(pred)) {
        return None;
    }
    Some(without_tests(file))
}

/// The masked code of `file`, with spaces for its tests and test-only items.
pub(super) fn without_tests(file: &File) -> Vec<u8> {
    let mut m = file.m.clone();
    let gated = cfg_spans_of(&file.m, file.src, true).into_iter().filter(|cfg| test_only(&cfg.pred)).map(|cfg| cfg.span);
    for (from, to) in file.tests.iter().map(|t| (t.attr, t.close)).chain(gated) {
        blank(&mut m, from, to + 1);
    }
    m
}

/// Whether the loop `of` goes on after the statement that ends at `end`: the next one is neither a
/// `return` nor a `break` out of that loop. `all` is every loop of the file.
pub(super) fn goes_on(m: &[u8], end: usize, of: &Loop, all: &[Loop]) -> bool {
    let next = skip_ws(m, end + usize::from(m.get(end) == Some(&b';')));
    if end >= of.close {
        return true;
    }
    if !is_word(m, next, b"break") {
        return !is_word(m, next, b"return");
    }
    let left = match label(m, skip_ws(m, next + "break".len())) {
        // `break 'rows` leaves every loop inside the one with the label too.
        Some(name) => all.iter().rfind(|l| l.repeats(end) && l.label(m) == Some(name)),
        None => all.iter().rfind(|l| l.repeats(end)),
    };
    left.is_none_or(|left| left.start > of.start)
}

/// The label at `at`: `rows` of `'rows`.
pub(super) fn label(m: &[u8], at: usize) -> Option<&[u8]> {
    let name = m.get(at..)?.strip_prefix(b"'")?;
    Some(&name[..name.iter().take_while(|&&c| is_ident(c)).count()])
}

/// The label in front of the loop or the block at `start`.
fn label_before(m: &[u8], start: usize) -> Option<&[u8]> {
    let before = m[..start].trim_ascii_end().strip_suffix(b":")?.trim_ascii_end();
    let from = before.len() - before.iter().rev().take_while(|&&c| is_ident(c)).count();
    before[..from].ends_with(b"'").then(|| &before[from..])
}

/// The braces of the loop or of the block with a label that the `break` or the `continue` at `at` is for.
pub(super) fn jump_target(m: &[u8], at: usize) -> Option<Span> {
    let word = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let name = label(m, skip_ws(m, at + word));
    let around = loops(m).into_iter().filter(|l| l.open < at && at < l.close && (name.is_none() || l.label(m) == name)).map(|l| l.open).max();
    let mut blocks = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open));
    let block = blocks.find(|&open| name.is_some() && label_before(m, open) == name);
    // An inner label hides an outer one of the same name.
    let open = around.max(block)?;
    Some((open, matching(m, open)?))
}

#[cfg(test)]
mod tests {
    use super::{Loop, goes_on, jump_target, loops};

    fn only(src: &str) -> (Loop, &[u8]) {
        let found = loops(src.as_bytes());
        assert_eq!(found.len(), 1, "{src}: {found:?}");
        (found[0], src.as_bytes())
    }

    #[test]
    fn an_impl_and_a_lifetime_are_no_loops() {
        let src = "impl Case for Kit { fn f(g: &dyn for<'a> Fn(&'a str)) { while a() { b() } loop { c() } } }";
        let starts: Vec<&str> = loops(src.as_bytes()).iter().map(|l| &src[l.start..l.open]).collect();
        assert_eq!(starts, ["while a() ", "loop "]);
        assert_eq!(loops(b"impl Case for Kit {} fn f() { let x in y; }"), []);
    }

    #[test]
    fn the_braces_of_a_pattern_are_not_the_body() {
        for (src, name) in [
            ("for Row { name, .. } in rows { body() }", "name"),
            ("for (at, Row { name, .. }) in rows { body() }", "name"),
            ("for Row { name } | Rule { name } in rows { body() }", "name"),
            ("while let Kind::Group { name, .. } = next() { body() }", "name"),
            ("while more() && let Some(Row { name }) = next() { body() }", "name"),
        ] {
            let (one, m) = only(src);
            assert_eq!(&src[one.open..=one.close], "{ body() }", "{src}");
            assert!(one.binds(m, name, one.open + 2), "{src}");
        }
    }

    #[test]
    fn a_loop_repeats_its_body_and_the_condition_of_a_while() {
        let (counted, _) = only("for x in list() { body() }");
        assert!(!counted.repeats("for x in ".len()) && counted.repeats("for x in list() { ".len()));
        let (checked, _) = only("while more() { body() }");
        assert!(checked.repeats("while ".len()) && checked.repeats("while more() { ".len()));
    }

    #[test]
    fn a_loop_over_a_written_out_number_of_passes_is_fixed() {
        for src in [
            "for x in [1, 2] {}",
            "for x in &[1, 2] {}",
            "for i in 0..64 {}",
            "for i in 1..=MAX {}",
            "for k in Kind::ALL {}",
            "for k in NAMES.iter() {}",
            "for (i, x) in [[1], [2]].into_iter().enumerate() {}",
            "for i in (0..64).rev() {}",
        ] {
            let (one, m) = only(src);
            assert!(one.is_fixed(m), "{src}");
        }
        for src in [
            "for x in items {}",
            "for i in 0..n {}",
            "for x in names.iter() {}",
            "for x in [first].into_iter().chain(items) {}",
            "for x in [a, b].concat() {}",
            "for x in NAMES.iter().chain(names) {}",
            "while i < 64 {}",
            "loop {}",
        ] {
            let (one, m) = only(src);
            assert!(!one.is_fixed(m), "{src}");
        }
    }

    #[test]
    fn a_loop_that_the_code_limits_to_one_pass_is_single() {
        for (head, single) in [
            ("for i in 0..1", true),
            ("for i in (3..=3).rev()", true),
            ("for i in 2..1", true),
            ("for x in &[first]", true),
            ("for x in [[1, 2]].iter()", true),
            ("for x in [0u8; 1]", true),
            ("for x in rows.iter().take(1).enumerate()", true),
            ("for i in 0..2", false),
            ("for i in 0..=1", false),
            ("for i in 0..n", false),
            ("for x in [1, 2]", false),
            ("for x in [0u8; 2]", false),
            ("for x in [0u8; COUNT]", false),
            ("for x in [first].into_iter().chain(rows)", false),
            ("for x in rows.iter().take(2)", false),
            ("for x in rows.iter().skip(1)", false),
            ("while more()", false),
            ("loop", false),
        ] {
            let src = format!("{head} {{}}");
            let (one, m) = only(&src);
            assert_eq!(one.is_single(m), single, "{head}");
        }
    }

    #[test]
    fn a_loop_that_ends_after_the_statement_does_not_go_on() {
        // For each loop, the outer one first, whether it goes on after `add();`.
        for (after, goes) in [
            ("more();", [true, true]),
            ("return;", [false, false]),
            ("break;", [true, false]),
            ("break 'items;", [true, false]),
            ("break 'files;", [false, false]),
        ] {
            let src = format!("'files: for f in files {{ 'items: for i in f.items() {{ add(); {after} }} }}");
            let (m, all) = (src.as_bytes(), loops(src.as_bytes()));
            let end = src.find("add();").unwrap() + "add()".len();
            let found: Vec<bool> = all.iter().map(|l| goes_on(m, end, l, &all)).collect();
            assert_eq!(found, goes, "{after}");
        }
    }

    #[test]
    fn a_jump_leaves_the_nearest_loop_or_the_one_with_its_label() {
        for (jump, target) in [
            ("break;", "{ JUMP }"),
            ("continue;", "{ JUMP }"),
            ("break 'rows;", "{ loop { JUMP } }"),
            ("break 'all;", "{ 'rows: for r in rows { loop { JUMP } } }"),
        ] {
            let src = format!("'all: {{ 'rows: for r in rows {{ loop {{ {jump} }} }} }}");
            let (open, close) = jump_target(src.as_bytes(), src.find(jump).unwrap()).unwrap();
            assert_eq!(src[open..=close], target.replace("JUMP", jump), "{jump}");
        }
        // Of two with one label, the inner one counts.
        for (src, target) in
            [("'a: loop { 'a: { break 'a; } }", "{ break 'a; }"), ("'a: { 'a: loop { if b { break 'a; } } }", "{ if b { break 'a; } }")]
        {
            let (open, close) = jump_target(src.as_bytes(), src.find("break").unwrap()).unwrap();
            assert_eq!(&src[open..=close], target, "{src}");
        }
        assert_eq!(jump_target(b"{ break; }", 2), None);
    }

    #[test]
    fn a_pass_binds_the_names_of_the_pattern_and_of_its_lets() {
        let src = "for (row, _) in rows { let mut names = vec![]; use_it(names) }";
        let (one, m) = only(src);
        let at = src.len() - 3;
        assert!(one.binds(m, "row", at) && one.binds(m, "names", at));
        assert!(!one.binds(m, "rows", at) && !one.binds(m, "use_it", at));
        let (one, m) = only("while let Some(row) = rows.next() { use_it(row) }");
        assert!(one.binds(m, "row", m.len() - 3) && !one.binds(m, "rows", m.len() - 3));
    }
}
