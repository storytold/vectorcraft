//! The loops of a file, for the rules about code that takes too long on a large input.

use super::flow::Span;
use super::{
    File, after_let, blank, bound_at, cfg_expr_value, cfg_spans_of, integer_literal, is_ident, is_test_file, let_binding, let_pattern_end, loop_open,
    matching, norm, norm_words, pattern_names, skip_ws, statement_end, words,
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

    /// What a `for` goes over, without the `&` and the `&mut` before it, the methods of [`SAME_LENGTH`] and the
    /// parentheses around it.
    fn list(&self, m: &[u8]) -> Option<String> {
        let written = norm_words(&m[self.over(m)?..self.open]);
        let mut over = written.as_str();
        loop {
            let list = over.trim_start_matches('&');
            // `&mut [a]`, but not `&mutants`.
            let borrowed = list.strip_prefix("mut").filter(|rest| !rest.bytes().next().is_some_and(is_ident));
            let list = borrowed.map_or(list, str::trim_start);
            let list = SAME_LENGTH.iter().find_map(|method| list.strip_suffix(method)).unwrap_or(list);
            let is_grouped = list.starts_with('(') && matching(list.as_bytes(), 0) == Some(list.len() - 1);
            let list = if is_grouped { &list[1..list.len() - 1] } else { list };
            if list.len() == over.len() {
                return Some(list.to_owned());
            }
            over = list;
        }
    }

    /// Whether the code shows that the loop has a pass: a `loop`, or a `for` over an array written out with at least
    /// one item.
    pub(super) fn has_pass(&self, m: &[u8]) -> bool {
        let Some(list) = self.list(m) else { return is_word(m, self.start, b"loop") };
        if !list.starts_with('[') || matching(list.as_bytes(), 0) != Some(list.len() - 1) {
            return false;
        }
        let items = list[1..list.len() - 1].trim();
        // `[item; 3]` has the number of its items after the `;`.
        match items.get(statement_end(items.as_bytes(), 0) + 1..) {
            Some(count) => integer_literal(count.trim()).is_some_and(|count| count > 0),
            None => !items.is_empty(),
        }
    }

    /// Whether the code says how often the loop runs: a `for` over an array or a range written out,
    /// or over a constant.
    pub(super) fn is_fixed(&self, m: &[u8]) -> bool {
        let Some(over) = self.list(m) else { return false };
        let over = over.as_str();
        // `[a, b]`, but not `[a].into_iter().chain(items)`.
        if over.starts_with('[') {
            return matching(over.as_bytes(), 0) == Some(over.len() - 1);
        }
        over.split_once("..").map_or_else(|| constant(over), |(from, to)| constant(from) && constant(to.trim_start_matches('=')))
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

/// The label in front of the loop or the block that starts at `at`: `rows` of `'rows: {`.
pub(super) fn label_before(m: &[u8], at: usize) -> Option<&[u8]> {
    let before = m[..at].trim_ascii_end().strip_suffix(b":")?.trim_ascii_end();
    let from = before.len() - before.iter().rev().take_while(|&&c| is_ident(c)).count();
    before[..from].ends_with(b"'").then(|| &before[from..])
}

/// The braces of the blocks in `m` that have a label, as `'setup: { … }`.
pub(super) fn labeled_blocks(m: &[u8]) -> Vec<Span> {
    let opens = (0..m.len()).filter(|&at| m[at] == b'{' && label_before(m, at).is_some());
    opens.filter_map(|open| Some((open, matching(m, open)?))).collect()
}

/// The label at `at`: `rows` of `'rows`.
pub(super) fn label(m: &[u8], at: usize) -> Option<&[u8]> {
    let name = m.get(at..)?.strip_prefix(b"'")?;
    Some(&name[..name.iter().take_while(|&&c| is_ident(c)).count()])
}

#[cfg(test)]
mod tests {
    use super::{Loop, goes_on, loops};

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
            "for x in &mut [1, 2] {}",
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
    fn a_loop_over_an_array_with_an_item_has_a_pass() {
        for (src, has_pass) in [
            ("for x in [a] {}", true),
            ("for x in &[a, b] {}", true),
            ("for x in &mut [a] {}", true),
            ("for x in (&mut [a, b]).iter_mut() {}", true),
            ("for x in &mut [] {}", false),
            ("for x in &mut items {}", false),
            ("for (i, x) in [a, b].iter().enumerate() {}", true),
            ("for x in [a; 3] {}", true),
            ("for x in [[0; 0]; 2usize] {}", true),
            ("for x in [[0; 0], [0; 0]] {}", true),
            ("loop {}", true),
            ("for x in [] {}", false),
            ("for x in [a; 0] {}", false),
            ("for x in [a; 0_usize] {}", false),
            // The number of items is not known here.
            ("for x in [a; COUNT] {}", false),
            ("for x in [a, b].iter().filter(is_new) {}", false),
            ("for x in items {}", false),
            ("while more() {}", false),
        ] {
            let (one, m) = only(src);
            assert_eq!(one.has_pass(m), has_pass, "{src}");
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
