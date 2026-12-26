//! The `counted-rows` rule: a long list in test code whose type gives the number of its rows.
//!
//! Two changes that each add a row to `let changes: [(&str, Change); 33] = [ … ]` both write 34. Git merges
//! them without a conflict, and the merged list has 35 rows and does not compile. Write
//! `let changes: [(&str, Change); _] = [ … ]`, or `const CHANGES: &[(&str, Change)] = &[ … ]`.
//!
//! The rule reads a `let`, `const` or `static` of test code that has an array type with a number written in
//! digits as its length, also behind a `&`, and an array literal as its value. It reports one with
//! [`MIN_ROWS`] or more rows that each start on a line of their own.
//!
//! These are not reported:
//!
//! - A length that is a constant or an expression, or a literal that repeats one value (`[0; 64]`).
//! - A list of numbers and characters, also in tuples and arrays: a matrix, the bytes of a file or a table
//!   of ranges has the size that its format gives it.
//! - A list whose length an assertion of the file compares with the same number (`assert_eq!(CASES.len(), 12)`).

use super::flow::unborrowed;
use super::tag_count::comparisons;
use super::{
    File, Hit, Rule, block_close, cfg_requires_test, enclosing_open, in_regions, integer_literal, is_assert_macro, is_ident, macro_calls, matching,
    name_at, norm, skip_ws, split_args, words,
};

/// The rows from which a list counts as one that changes add to.
const MIN_ROWS: usize = 8;

/// The types whose lists are data of a fixed size.
const NUMBERS: &[&str] = &["u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "char"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut hits = vec![];
    for keyword in ["let", "const", "static"] {
        for at in words(m, keyword.as_bytes(), 0, m.len()) {
            let Some(list) = counted(m, at + keyword.len()) else { continue };
            let item = keyword != "let";
            if !(in_regions(&file.regions, at) || item && is_test_item(m, at)) {
                continue;
            }
            // The name holds in the block of the declaration, for a local from there on. A path reaches an
            // item from the rest of the file.
            let start = if item { enclosing_open(m, at).unwrap_or(0) } else { list.end };
            let length = format!("{}.len()", String::from_utf8_lossy(list.name));
            let path = format!("::{length}");
            if length_is_asserted(m, (start, block_close(m, at)), list.count, &|side| side == length)
                || item && length_is_asserted(m, (0, m.len()), list.count, &|side| side.ends_with(&path))
            {
                continue;
            }
            let name = String::from_utf8_lossy(list.name);
            let note = format!("the type of `{name}` counts its {} rows by hand", list.rows);
            let mut hit = file.hit(at, Rule::CountedRows, file.test_at(at), note);
            hit.last = file.lines.of(list.type_end);
            hits.push(hit);
        }
    }
    hits
}

/// Whether the item whose keyword is at `at` has a `#[cfg(test)]` of its own.
fn is_test_item(m: &[u8], at: usize) -> bool {
    let start = m[..at].iter().rposition(|c| matches!(c, b';' | b'{' | b'}')).map_or(0, |end| end + 1);
    words(m, b"cfg", start, at).into_iter().any(|cfg| {
        let open = skip_ws(m, cfg + "cfg".len());
        m.get(open) == Some(&b'(') && matching(m, open).is_some_and(|close| cfg_requires_test(&m[open + 1..close]))
    })
}

/// A list with a counted type: its name, the length in the type, the `]` that ends the type, the `]` that
/// ends the value, and the rows that start on lines of their own.
struct Counted<'a> {
    name: &'a [u8],
    count: i128,
    type_end: usize,
    end: usize,
    rows: usize,
}

/// The list that is declared after the keyword that ends at `at`.
fn counted(m: &[u8], at: usize) -> Option<Counted<'_>> {
    let (mut from, mut to) = name_at(m, at);
    if &m[from..to] == b"mut" {
        (from, to) = name_at(m, to);
    }
    let (name, colon) = (&m[from..to], skip_ws(m, to));
    if name.is_empty() || m.get(colon) != Some(&b':') {
        return None;
    }
    let open = array_open(m, colon + 1)?;
    let type_end = matching(m, open)?;
    let (item, length) = m[open + 1..type_end].split_at(m[open + 1..type_end].iter().rposition(|&c| c == b';')?);
    let count = integer_literal(&norm(&length[1..]))?;
    let equals = skip_ws(m, type_end + 1);
    if m.get(equals) != Some(&b'=') || numbers_only(item) {
        return None;
    }
    let value = array_open(m, equals + 1)?;
    let end = matching(m, value)?;
    // `[…][1]` and `[…].len()` are other values than the list. `map` keeps the number of rows.
    let after = skip_ws(m, end + 1);
    if m.get(after) != Some(&b';') && !m[after..].starts_with(b".map(") {
        return None;
    }
    let rows = split_args(m, value + 1, end).into_iter().filter(|&(from, _)| starts_a_line(m, skip_ws(m, from))).count();
    (rows >= MIN_ROWS).then_some(Counted { name, count, type_end, end, rows })
}

/// The `[` of an array type or an array literal at `at`, also behind a `&` with a lifetime.
fn array_open(m: &[u8], at: usize) -> Option<usize> {
    let mut at = skip_ws(m, at);
    if m.get(at) == Some(&b'&') {
        at = skip_ws(m, at + 1);
        if m.get(at) == Some(&b'\'') {
            at = skip_ws(m, name_at(m, at + 1).1);
        }
    }
    (m.get(at) == Some(&b'[')).then_some(at)
}

/// Whether the type is made of numbers and characters by value, as in `(u16, [f64; COLUMNS])`. A list of slices
/// of bytes, `&[u8]`, can be a list of cases.
fn numbers_only(item: &[u8]) -> bool {
    // The length of an inner array stands between its `;` and its `]`.
    let mut parts = item.split(|&c| c == b';');
    let first = parts.next().unwrap_or_default();
    let rest = parts.map(|part| part.iter().position(|&c| c == b']').map_or(part, |end| &part[end..]));
    let mut names = std::iter::once(first).chain(rest).flat_map(|part| part.split(|&c| !is_ident(c))).filter(|word| !word.is_empty());
    !item.contains(&b'&') && names.all(|word| NUMBERS.iter().any(|number| number.as_bytes() == word))
}

/// Whether only spaces stand before `at` in its line.
fn starts_a_line(m: &[u8], at: usize) -> bool {
    m[..at].iter().rev().take_while(|&&c| c != b'\n').all(u8::is_ascii_whitespace)
}

/// Whether an assertion between `from` and `to` compares an expression that `is_length` takes with `count`.
fn length_is_asserted(m: &[u8], (from, to): (usize, usize), count: i128, is_length: &dyn Fn(&str) -> bool) -> bool {
    let text = |span| {
        let (from, to) = unborrowed(m, span);
        norm(&m[from..to])
    };
    macro_calls(m, from, to).iter().filter(|a| is_assert_macro(&a.name)).any(|a| {
        comparisons(m, a).into_iter().any(|(op, left, right)| {
            let (left, right) = (text(left), text(right));
            let expects = |length: &str, number: &str| is_length(length) && integer_literal(number) == Some(count);
            op == "==" && (expects(&left, &right) || expects(&right, &left))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits_in(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "counted-rows").collect()
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        hits_in("crates/x/src/tests.rs", src)
    }

    /// `count` rows, each on a line of its own.
    fn rows(row: &str, count: usize) -> String {
        format!("\n    {row},").repeat(count) + "\n"
    }

    #[test]
    fn a_long_list_with_a_counted_type_is_reported() {
        for (head, row) in [
            ("let changes: [(&str, Change); 9] = [", "(\"a (\", |app| app.a = 1)"),
            ("let mut changes: [Case; 9] = [", "Case { a: 1, b: [1, 2] }"),
            ("let changes: [(&str, bool); 9usize] = [", "(\"a\", 1 < 2)"),
            ("let changes: [fn(&mut App); 9] = [", "|app| app.a = 1"),
            ("let changes: [(&str, [u8; 3]); 9] = [", "(\"a\", [0; 3])"),
            ("let changes: &[&str; 9] = &[", "\"a\""),
            ("let changes: [&[u8]; 9] = [", "b\"a\""),
            ("const CHANGES: [&str; 9] = [", "\"a\""),
            ("const CHANGES: &'static [&str; 9] = &[", "\"a\""),
            ("static CHANGES: [&str; 9] = [", "\"a\""),
            ("pub(crate) const ALL: [Kind; 9] = [", "Kind::A"),
        ] {
            let src = format!("fn t() {{\n    {head}{}];\n}}\n", rows(row, 9));
            assert_eq!(hits(&src).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{head}");
        }
    }

    #[test]
    fn a_list_that_takes_its_length_from_its_rows_is_not_reported() {
        for head in [
            "let changes: [(&str, u8); _] = [",
            "let changes: &[(&str, u8)] = &[",
            "let changes = [",
            "let changes: Vec<(&str, u8)> = vec![",
            "const CHANGES: &[(&str, u8)] = &[",
            "let changes: [(&str, u8); COUNT] = [",
            "let changes: [(&str, u8); 3 * 3] = [",
        ] {
            let src = format!("fn t() {{\n    {head}{}];\n}}\n", rows("(\"a\", 1)", 9));
            assert_eq!(hits(&src), [], "{head}");
        }
    }

    #[test]
    fn only_rows_on_lines_of_their_own_count() {
        let list = |rows: &str| hits(&format!("fn t() {{\nlet names: [&str; 8] = [{rows}];\n}}\n")).len();
        assert_eq!(list(&rows("\"a\"", 8)), 1);
        assert_eq!(list(&rows("\"a\"", 7)), 0, "a short list");
        assert_eq!(list(&"\"a\", ".repeat(8)), 0, "one line");
        assert_eq!(list(&rows("\"a\", \"b\"", 4)), 0, "two rows on each line");
        assert_eq!(list(&rows("/* why */ \"a\"", 8)), 1, "a comment before each row");
        assert_eq!(list(&rows("// \"b\",\n    \"a\"", 7)), 0, "rows in comments");
        // The list ends with a row that has no comma.
        assert_eq!(list(&format!("{}\"a\"\n", rows("\"a\"", 7))), 1);
        assert_eq!(hits("fn t() {\nlet zeros: [Cell; 64] = [Cell::NEW; 64];\n}\n"), []);
    }

    #[test]
    fn data_of_a_fixed_size_is_not_reported() {
        for (item, row) in [
            ("u8", "0x1F"),
            ("[f64; 9]", "[0.0; 9]"),
            ("[[f64; COLUMNS]; 2 * ROWS]", "[[0.0; COLUMNS]; 2 * ROWS]"),
            ("(u16, u16, u32)", "(256, 3, 1)"),
            ("(char, char)", "('a', 'b')"),
            ("(usize, [f32; 3])", "(1, [0.0, 0.5, 1.0])"),
        ] {
            let src = format!("const TABLE: [{item}; 9] = [{}];\n", rows(row, 9));
            assert_eq!(hits(&src), [], "{item}");
        }
        let cells = format!("const TABLE: [[Cell; 2]; 9] = [{}];\n", rows("[Cell::NEW; 2]", 9));
        assert_eq!(hits(&cells).len(), 1, "a table of another type");
    }

    #[test]
    fn a_list_whose_length_an_assertion_expects_is_not_reported() {
        let after = |line: &str| hits(&format!("fn t() {{\nlet names: [&str; 9] = [{}];\n{line}\n}}\n", rows("\"a\"", 9))).len();
        for line in ["assert_eq!(names.len(), 9);", "assert_eq!(9, names.len(), \"{names:?}\");", "assert!(ok && names.len() == 9);"] {
            assert_eq!(after(line), 0, "{line}");
        }
        for line in [
            "assert_eq!(found.len(), names.len());",
            "assert_eq!(other_names.len(), 9);",
            "assert_eq!(found, 9, \"{}\", names.len());",
            "assert!(names.len() > 4);",
            "let names = few();\nassert_eq!(names.len(), 3);",
            "}\nfn other() {\nassert_eq!(names.len(), 9);",
        ] {
            assert_eq!(after(line), 1, "{line}");
        }
        let item = |line: &str| hits(&format!("fn t() {{\n{line}\n}}\nconst NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9))).len();
        assert_eq!(item("assert_eq!(NAMES.len(), 9);"), 0);
        assert_eq!(item("assert_eq!(super::NAMES.len(), 9);"), 0);
        assert_eq!(item("assert_eq!(OTHER_NAMES.len(), 9);"), 1);
        assert_eq!(item("run(NAMES.len());"), 1);
        // The constant of another function is another list.
        let list = format!("const NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9));
        let both = format!("fn t() {{\n{list}}}\nfn u() {{\n{list}assert_eq!(NAMES.len(), 9);\n}}\n");
        assert_eq!(hits(&both).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        // An associated constant is read through its type.
        let ours = format!("impl Kind {{\n{list}}}\nfn t() {{\nassert_eq!(Kind::NAMES.len(), 9);\n}}\n");
        assert_eq!(hits(&ours), []);
        assert_eq!(hits(&ours.replace("Kind::NAMES.len(), 9", "Other::NAMES.len(), 3")).len(), 1, "the constant of another type");
    }

    #[test]
    fn a_value_other_than_the_list_is_not_reported() {
        let end = |end: &str| hits(&format!("fn t() {{\nlet names: [&str; 9] = [{}]{end};\n}}\n", rows("[\"a\"; 9]", 9))).len();
        assert_eq!(end(""), 1);
        assert_eq!(end(".map(|row| row[0])"), 1, "as many rows");
        assert_eq!(end("[2]"), 0);
        assert_eq!(end(".concat().try_into().unwrap()"), 0);
    }

    #[test]
    fn only_test_code_is_read() {
        let list = format!("const NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9));
        assert_eq!(hits_in("crates/x/src/lib.rs", &list), []);
        let tests = format!("{list}#[cfg(test)]\nmod tests {{\n{list}}}\n");
        assert_eq!(hits_in("crates/x/src/lib.rs", &tests).iter().map(|h| h.line).collect::<Vec<_>>(), [14]);
        assert_eq!(hits_in("crates/x/tests/names.rs", &list).len(), 1);
        for (cfg, count) in [("test", 1), ("all(test, unix)", 1), ("unix", 0), ("not(test)", 0)] {
            let own = format!("use a::b;\n#[cfg({cfg})]\n#[rustfmt::skip]\npub(crate) {list}");
            assert_eq!(hits_in("crates/x/src/lib.rs", &own).len(), count, "{cfg}");
        }
        let before = format!("#[cfg(test)]\nconst FEW: [&str; 1] = [\"a\"];\n{list}");
        assert_eq!(hits_in("crates/x/src/lib.rs", &before), [], "the attribute of the item before");
    }

    #[test]
    fn the_hit_covers_the_declaration_and_takes_a_reason() {
        let src = format!("#[test]\nfn t() {{\nlet changes: [(\n    &str,\n    Change,\n); 9] = [{}];\n}}\n", rows("(\"a\", change)", 9));
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.last, h.test.as_str())).collect::<Vec<_>>(), [(3, 6, "t")]);
        assert!(found[0].note.contains("`changes` counts its 9 rows"), "{}", found[0].note);
        assert!(touches(&found[0], Some(&[6].into())), "the count, which a new row changes");
        assert!(!touches(&found[0], Some(&[8].into())), "an edit of a row");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("counted-rows") && failed.contains("; _]"), "{failed}");
        let allowed = src.replace("let changes", "// test-lint: allow counted-rows the format has nine\nlet changes");
        assert_ne!(src, allowed);
        assert_eq!(hits(&allowed), []);
    }
}
