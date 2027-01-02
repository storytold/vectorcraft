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
//!   The assertion has to name this list: `Other::CASES`, `other::CASES` and a `CASES` declared in a block
//!   closer to the assertion are other lists. A name that different test builds import from different places
//!   can be any of them, except an import under `cfg(x)` when the assertion is under `cfg(not(x))`, or the other
//!   way around. The rule compares no other pair of `cfg`s, such as `unix` and `windows`. A file
//!   that a `#[path]` or an `include!` loads can be a module of any name.
//!
//! A file whose `mod` declaration holds only in test builds (`#[cfg(test)] mod cases;`) is test code.

use super::flow::{type_name, unborrowed};
use super::loops::{is_word, test_only};
use super::tag_count::comparisons;
use super::{
    File, Hit, Rule, angle_end, associated_item_header, block_close, can_run_in_tests, cfg_requires_test, cfgs_at, enclosing_block, in_regions,
    inline_module_blocks, inner_binding, integer_literal, is_assert_macro, is_ident, item_at, let_binding_for, macro_calls, matching, module_parent,
    name_at, norm, norm_words, skip_ws, split_args, statement_end, use_leaves, words,
};

/// The rows from which a list counts as one that changes add to.
const MIN_ROWS: usize = 8;

/// The types whose lists are data of a fixed size.
const NUMBERS: &[&str] = &["u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "char"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let m = &file.m;
    let in_tests = |pred: &String| test_only(pred) && can_run_in_tests(pred);
    let loaded_by_tests = module_cfgs.iter().any(in_tests);
    let mut hits = vec![];
    for keyword in ["let", "const", "static"] {
        for at in words(m, keyword.as_bytes(), 0, m.len()) {
            let Some(list) = counted(m, at + keyword.len()) else { continue };
            let item = keyword != "let";
            if !(loaded_by_tests || in_regions(&file.regions, at) || item && is_test_item(m, at)) {
                continue;
            }
            if cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| !can_run_in_tests(pred)) {
                continue;
            }
            // A local has its name from there to the end of its block. A path reaches an item from the rest
            // of the file.
            let within = if item { (0, m.len()) } else { (list.end, block_close(m, at)) };
            let length = format!("{}.len()", String::from_utf8_lossy(list.name));
            let is_length = |side: &str, pos: usize| match side.strip_suffix(&length) {
                Some("") if item => item_named(file, list.name, at, pos),
                Some("") => local_named(file, list.name, list.end, pos),
                Some(path) => item && path.strip_suffix("::").is_some_and(|path| leads_to(file, path, at, pos)),
                None => false,
            };
            if length_is_asserted(m, within, list.count, &is_length) {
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

/// Whether an assertion between `from` and `to` compares an expression that `is_length` takes, given its text
/// and its place, with `count`.
fn length_is_asserted(m: &[u8], (from, to): (usize, usize), count: i128, is_length: &dyn Fn(&str, usize) -> bool) -> bool {
    let read = |span| {
        let (from, to) = unborrowed(m, span);
        (norm(&m[from..to]), from)
    };
    macro_calls(m, from, to).iter().filter(|a| is_assert_macro(&a.name)).any(|a| {
        comparisons(m, a).into_iter().any(|(op, left, right)| {
            let (left, right) = (read(left), read(right));
            let expects = |length: &(String, usize), number: &str| integer_literal(number) == Some(count) && is_length(&length.0, length.1);
            op == "==" && (expects(&left, &right.0) || expects(&right, &left.0))
        })
    })
}

/// Whether each build with the code at `pos` also has the code at `at`: every `cfg` of the code at `at` has the predicate
/// of one that covers the code at `pos`. Two statements with a `#[cfg(unix)]` each are in the same builds.
pub(super) fn is_there(file: &File, at: usize, pos: usize) -> bool {
    let here = cfgs_at(&file.cfgs, pos);
    cfgs_at(&file.cfgs, at).iter().all(|(gate, ..)| here.iter().any(|(own, ..)| own == gate))
}

/// Whether no build has both the declaration at `at` and the code at `pos`, because one of them has a `cfg` of `x`
/// and the other one of `not(x)`.
fn is_opposed(file: &File, at: usize, pos: usize) -> bool {
    let (there, here) = (cfgs_at(&file.cfgs, at), cfgs_at(&file.cfgs, pos));
    let denies = |a: &str, b: &str| a.strip_prefix("not(").and_then(|a| a.strip_suffix(')')) == Some(b);
    there.iter().any(|(a, ..)| here.iter().any(|(b, ..)| denies(a, b) || denies(b, a)))
}

/// Whether `name` at `pos` is the local whose list ends at `end`: no later binding of the name is in scope
/// there, and no function starts in between, which could not read the local.
fn local_named(file: &File, name: &[u8], end: usize, pos: usize) -> bool {
    let m = &file.m;
    let after = &m[end..block_close(m, end)];
    let bound = let_binding_for(after, name, pos - end, &|at| is_there(file, end + at, pos))
        .or_else(|| inner_binding(after, &String::from_utf8_lossy(name), pos - end));
    let inner_function = |at| item_at(m, at).is_some_and(|(.., open, close)| open < pos && pos < close);
    bound.is_none() && !words(m, b"fn", end, pos).into_iter().any(inner_function)
}

/// Whether `name` alone at `pos` is the `const` or `static` declared at `at`: `pos` is in the block of the
/// declaration, and in no smaller block with a declaration of that name. A bare name is never an associated
/// constant.
fn item_named(file: &File, name: &[u8], at: usize, pos: usize) -> bool {
    let m = &file.m;
    // The `{` of the block around a declaration when the name holds at `pos`; the file starts before all.
    let holds = |at: usize| match enclosing_block(m, at) {
        None => Some(0),
        Some((open, start)) => {
            let around = open < pos && matching(m, open).is_some_and(|close| pos < close);
            (around && associated_item_header(&m[start..open]).is_none()).then_some(open + 1)
        }
    };
    let is_item = |at: usize| {
        let before = m[..at].trim_ascii_end();
        let before = before.strip_suffix(b"mut").map_or(before, |b| b.trim_ascii_end());
        [b"const".as_slice(), b"static"].iter().any(|k| !words(m, k, before.len().saturating_sub(k.len()), before.len()).is_empty())
    };
    holds(at).is_some_and(|own| {
        let mut others = words(m, name, 0, m.len()).into_iter().filter(|&other| is_item(other));
        !others.any(|other| holds(other).is_some_and(|open| open > own) && is_there(file, other, pos))
    })
}

/// The names of the modules or types that `alias` can stand for at `pos`: the one that the closest import
/// in force there renames (`use a::cases as alias;`), or `alias` itself without one, and the ones of the
/// imports that only some builds have (`#[cfg(feature = "x")] use a::cases as alias;`). An import that no test
/// build has does not count, nor does one in a block further out than the import in force, or one whose `cfg` is
/// the opposite of a `cfg` around `pos`.
fn names_of(file: &File, alias: &str, pos: usize) -> Vec<String> {
    let m = &file.m;
    let module = inline_module_blocks(m, pos);
    let (in_force, conditional): (Vec<_>, Vec<_>) = words(m, b"use", 0, m.len())
        .into_iter()
        .filter(|&at| cfgs_at(&file.cfgs, at).iter().all(|(pred, _, _)| can_run_in_tests(pred)))
        .filter_map(|at| {
            let tree = norm_words(&m[at + 3..statement_end(m, at)]);
            let name = use_leaves(&tree).into_iter().find_map(|leaf| {
                let (source, renamed) = leaf.split_once(" as ")?;
                let source = source.trim_end_matches("::self");
                (renamed == alias).then(|| source.rsplit("::").next().unwrap_or(source).to_owned())
            })?;
            let scope = enclosing_block(m, at).map_or(0, |(open, _)| open + 1);
            let visible = scope <= pos && pos < block_close(m, at) && inline_module_blocks(m, at) == module;
            (visible && !is_opposed(file, at, pos)).then(|| (scope, name, is_there(file, at, pos)))
        })
        .partition(|&(.., is_there)| is_there);
    let (closest, name, _) = in_force.into_iter().max_by_key(|&(scope, ..)| scope).unwrap_or_else(|| (0, alias.to_owned(), true));
    let others = conditional.into_iter().filter(|&(scope, ..)| scope >= closest).map(|(_, name, _)| name);
    others.chain([name]).collect()
}

/// Where the type of the qualified path `open..end` ends: at the `as` in front of its trait, outside the arguments
/// of the type, or at `end` without one.
fn qualified_type_end(m: &[u8], open: usize, end: usize) -> usize {
    let mut at = open + 1;
    while at < end && !is_word(m, at, b"as") {
        at = match m[at] {
            b'<' => angle_end(m, at),
            b'(' | b'[' | b'{' => matching(m, at).map_or(end, |close| close + 1),
            _ => at + 1,
        };
    }
    at.min(end)
}

/// Whether the type of the qualified path at `pos`, `<Kind>` or `<a::Kind<u8> as Names>`, names the type `own`.
fn qualifies(file: &File, pos: usize, own: &str) -> bool {
    let m = &file.m;
    let open = skip_ws(m, pos);
    let end = angle_end(m, open);
    let text = norm(&m[open + 1..qualified_type_end(m, open, end)]);
    // The types in the arguments of the type have lists of their own.
    let path = text.split(['<', '>']).next().unwrap_or_default().trim_end_matches(':');
    let name = path.rsplit("::").next().unwrap_or(path);
    let name = name.strip_prefix("r#").unwrap_or(name);
    if name == "Self" { type_around(m, pos).as_deref() == Some(own) } else { names_of(file, name, pos).iter().any(|name| name == own) }
}

/// Whether `path` before the name at `pos` (`super`, `Kind`, `crate::names`) leads to the item declared at `at`.
pub(super) fn leads_to(file: &File, path: &str, at: usize, pos: usize) -> bool {
    let m = &file.m;
    let names = |at| inline_module_blocks(m, at).into_iter().map(|(_, name)| String::from_utf8_lossy(name).into_owned()).collect::<Vec<_>>();
    let modules = names(at);
    if let Some((open, start)) = enclosing_block(m, at)
        && inline_module_blocks(m, at).last().is_none_or(|&(module, _)| module != open)
    {
        return match associated_item_header(&m[start..open]) {
            Some((b"impl", _)) => {
                let own = impl_type(m, start, open);
                if path == "Self" {
                    return type_around(m, pos) == Some(own);
                }
                if path.starts_with('<') {
                    return qualifies(file, pos, &own);
                }
                let name = path.split("::<").next().unwrap_or(path).rsplit("::").next().unwrap_or(path);
                names_of(file, name, pos).contains(&own)
            }
            // Every type that takes the value from the trait has the list.
            Some(_) => true,
            // No path leads into a function.
            None => false,
        };
    }
    let parts: Vec<&str> = path.split("::").filter(|part| !part.is_empty()).collect();
    match parts.first() {
        None | Some(&("self" | "super" | "crate")) => module_leads_to(file, parts, names(pos), &modules),
        Some(name) => names_of(file, name, pos).iter().any(|name| {
            let mut parts = parts.clone();
            parts[0] = name;
            module_leads_to(file, parts, names(pos), &modules)
        }),
    }
}

/// Whether the path of modules `parts`, written in the inline modules `from_here` of the file, leads to its
/// inline `modules`.
fn module_leads_to(file: &File, mut parts: Vec<&str>, mut from_here: Vec<String>, modules: &[String]) -> bool {
    // A `#[path]` or an `include!` can load the file under any name.
    let reaches = |parts: &[&str]| {
        if file.alternate_module {
            // The crate root has no inline module.
            (!parts.is_empty() || modules.is_empty()) && parts.iter().rev().zip(modules.iter().rev()).all(|(a, b)| a == b)
        } else {
            ends_alike(parts, &file_modules(file.path, modules))
        }
    };
    if matches!(parts.first(), Some(&("self" | "super"))) {
        while let Some(&part @ ("self" | "super")) = parts.first() {
            parts.remove(0);
            if part == "super" && from_here.pop().is_none() {
                // Above the file: only a path back down can lead here.
                return !parts.is_empty() && reaches(&parts);
            }
        }
        from_here.extend(parts.into_iter().map(str::to_owned));
        return from_here == modules;
    }
    parts.retain(|&part| part != "crate");
    reaches(&parts)
}

/// The modules from the crate root to the inline `modules` of the file at `path`.
pub(super) fn file_modules(path: &str, modules: &[String]) -> Vec<String> {
    let below = path.rsplit_once("/src/").or_else(|| path.rsplit_once("/tests/")).map_or(path, |(_, below)| below);
    let mut of_file: Vec<String> = below.trim_end_matches(".rs").split('/').map(str::to_owned).collect();
    if module_parent(path).is_none() {
        // A crate root: `lib.rs`, `main.rs`, `bin/names.rs`, `tests/names.rs`.
        of_file.clear();
    } else if of_file.last().is_some_and(|last| last == "mod") {
        of_file.pop();
    }
    of_file.extend_from_slice(modules);
    of_file
}

/// Whether the shorter of a path and the modules of an item is the end of the other. The crate root is only
/// reached by a path without modules.
fn ends_alike(path: &[&str], modules: &[String]) -> bool {
    path.is_empty() == modules.is_empty() && path.iter().rev().zip(modules.iter().rev()).all(|(a, b)| a == b)
}

/// The type of the `impl` whose head runs from `start` to the `{` at `open`.
fn impl_type(m: &[u8], start: usize, open: usize) -> String {
    type_name(m, before_where(m, start, open))
}

/// The head from `start` to `open` up to its `where`.
fn before_where(m: &[u8], start: usize, open: usize) -> (usize, usize) {
    (start, words(m, b"where", start, open).first().copied().unwrap_or(open))
}

/// The type of the `impl` around `pos`, which `Self` stands for.
pub(super) fn type_around(m: &[u8], pos: usize) -> Option<String> {
    impl_head(m, pos).map(|head| type_name(m, head))
}

/// The head of the `impl` around `pos`, without its `where`.
pub(super) fn impl_head(m: &[u8], pos: usize) -> Option<(usize, usize)> {
    let mut at = pos;
    while let Some((open, start)) = enclosing_block(m, at) {
        if let Some((keyword, _)) = associated_item_header(&m[start..open]) {
            return (keyword == b"impl").then(|| before_where(m, start, open));
        }
        at = open;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Overrides, finish, lint_file, module_cfgs, touches};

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
        assert_eq!(item("assert_eq!(self::NAMES.len(), 9);"), 0);
        assert_eq!(item("}\nmod inner {\nassert_eq!(super::NAMES.len(), 9);"), 0);
        assert_eq!(item("assert_eq!(super::NAMES.len(), 9);"), 1, "the constant of the module above");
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
    fn an_assertion_about_another_list_of_the_same_name_and_length_does_not_count() {
        let list = format!("const NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9));
        // `at` stands for the list, and the assertion is in a function after it or around it.
        let found = |src: &str| hits_in("crates/x/src/names/tests.rs", &src.replace("LIST", &list)).len();
        for (src, asserted) in [
            ("impl Kind {\nLIST}\n", "Kind::NAMES"),
            ("impl Kind {\nLIST}\n", "super::Kind::NAMES"),
            ("impl Kind {\nLIST}\nuse super::Kind as K;\n", "K::NAMES"),
            ("impl<T> Names for Kind<T> where T: Copy {\nLIST}\n", "Kind::<u8>::NAMES"),
            ("impl<T> Names for Kind<T> {\nLIST}\n", "<Kind<u8> as Names>::NAMES"),
            ("impl Names for Kind {\nLIST}\n", "<r#Kind as Names>::NAMES"),
            ("impl Kind {\nLIST}\n", "<Kind>::NAMES"),
            ("impl<T> Names for Kind<T> {\nLIST}\n", "<super::Kind::<u8> as Names>::NAMES"),
            ("impl<T> Names<T> for Kind {\nLIST}\n", "<Kind as Names<<Row as Source>::Item>>::NAMES"),
            ("impl<T> Names for Kind<T> {\nLIST}\n", "<Kind<<Row as Source>::Item> as Names>::NAMES"),
            ("impl Kind {\nLIST}\nuse super::Kind as K;\n", "<K>::NAMES"),
            ("impl Names for Kind {\nLIST}\nuse super::Kind as K;\n", "<K as Names>::NAMES"),
            (
                "impl Kind {\nLIST}\n#[cfg(feature = \"x\")]\nuse super::Kind as K;\n#[cfg(not(feature = \"x\"))]\nuse super::Other as K;\n",
                "K::NAMES",
            ),
            ("mod a {\nLIST}\n#[cfg(unix)]\nuse self::a as fixtures;\n#[cfg(windows)]\nuse self::b as fixtures;\n", "fixtures::NAMES"),
            ("trait Names {\nLIST}\n", "Kind::NAMES"),
            ("mod a {\nLIST}\n", "a::NAMES"),
            ("mod a {\nLIST}\n", "self::a::NAMES"),
            ("mod a {\nLIST}\nuse self::a as fixtures;\n", "fixtures::NAMES"),
            ("mod a {\nmod b {\nLIST}\n}\nuse a::{b as fixtures};\n", "fixtures::NAMES"),
            ("mod outer {\nmod inner {\nLIST}\n}\nuse crate::names::tests::outer as fixtures;\n", "fixtures::inner::NAMES"),
            ("mod a {\nLIST}\n", "crate::names::tests::a::NAMES"),
            ("LIST", "tests::NAMES"),
            ("LIST", "NAMES"),
            ("fn u() {\nLIST}\nLIST", "NAMES"),
        ] {
            let src = format!("{src}fn t() {{\nassert_eq!({asserted}.len(), 9);\n}}\n");
            // The list in `u` is another one, which nothing asserts.
            assert_eq!(found(&src), usize::from(src.contains("fn u")), "{src}");
        }
        for (src, asserted) in [
            ("impl Kind {\nLIST}\n", "Other::NAMES"),
            ("impl Kind {\nLIST}\nuse super::Other as K;\n", "K::NAMES"),
            ("impl Kind {\nLIST}\n", "NAMES"),
            ("impl Names for Kind {\nLIST}\n", "<Other as Names>::NAMES"),
            ("impl Kind {\nLIST}\n", "<Other>::NAMES"),
            ("impl Kind {\nLIST}\n", "<Wrapper<Kind>>::NAMES"),
            ("impl Names for Kind {\nLIST}\n", "<Wrapper<Kind> as Names>::NAMES"),
            ("impl Names for Kind {\nLIST}\nuse super::Other as K;\n", "<K as Names>::NAMES"),
            (
                "impl Kind {\nLIST}\n#[cfg(feature = \"x\")]\nuse super::Other as K;\n#[cfg(not(feature = \"x\"))]\nuse super::Third as K;\n",
                "K::NAMES",
            ),
            ("impl<T> Names<T> for Kind {\nLIST}\n", "<Other as Names<<Kind as Source>::Item>>::NAMES"),
            ("impl Kind {\nLIST}\n#[cfg(any())]\nuse super::Kind as K;\nuse super::Other as K;\n", "K::NAMES"),
            ("impl Kind {\nLIST}\n#[cfg(not(test))]\nuse super::Kind as K;\n#[cfg(test)]\nuse super::Other as K;\n", "K::NAMES"),
            ("mod a {\nLIST}\n", "b::NAMES"),
            ("mod a {\nLIST}\nuse self::b as fixtures;\n", "fixtures::NAMES"),
            ("mod a {\nmod b {\nLIST}\n}\nuse a::{c as fixtures};\n", "fixtures::NAMES"),
            ("mod outer {\nmod inner {\nLIST}\n}\nuse crate::names::tests::other as fixtures;\n", "fixtures::inner::NAMES"),
            ("mod a {\nLIST}\n", "crate::b::a::NAMES"),
            ("mod a {\nLIST}\n", "super::NAMES"),
            ("LIST", "other::NAMES"),
            ("LIST", "Kind::NAMES"),
            ("LIST", "crate::NAMES"),
            ("fn u() {\nLIST}\n", "u::NAMES"),
        ] {
            let src = format!("{src}fn t() {{\nassert_eq!({asserted}.len(), 9);\n}}\n");
            assert_eq!(found(&src), 1, "{src}");
        }
        // An import in the function hides the one of some builds outside it.
        let hidden = |inner: &str| {
            let outer = "impl Kind {\nLIST}\n#[cfg(feature = \"x\")]\nuse super::Kind as K;\n";
            found(&format!("{outer}fn t() {{\n{inner}use super::Other as K;\nassert_eq!(K::NAMES.len(), 9);\n}}\n"))
        };
        assert_eq!((hidden(""), hidden("#[cfg(unix)]\n")), (1, 0));
        // The assertion is in the builds of one of the two imports.
        let under = |cfg: &str, own: &str, other: &str| {
            let imports = format!("#[cfg(feature = \"x\")]\nuse super::{own} as K;\n#[cfg(not(feature = \"x\"))]\nuse super::{other} as K;\n");
            found(&format!("impl Kind {{\nLIST}}\n{imports}#[cfg({cfg})]\nfn t() {{\nassert_eq!(K::NAMES.len(), 9);\n}}\n"))
        };
        assert_eq!((under("not(feature = \"x\")", "Kind", "Other"), under("feature = \"x\"", "Kind", "Other")), (1, 0));
        assert_eq!((under("not(feature = \"x\")", "Other", "Kind"), under("feature = \"x\"", "Other", "Kind")), (0, 1));
        // `Self` is the type of the block around it.
        let own = |name: &str| found(&format!("impl Kind {{\nLIST}}\nimpl {name} {{\nfn t() {{\nassert_eq!(Self::NAMES.len(), 9);\n}}\n}}\n"));
        assert_eq!((own("Kind"), own("Other")), (0, 1));
        // The declaration closest to the assertion is the one it reads.
        let inner = "LISTfn t() {\nconst NAMES: [&str; 9] = names();\nassert_eq!(NAMES.len(), 9);\n}\n";
        assert_eq!(found(inner), 1);
        assert_eq!(found(&inner.replace("const NAMES: [&str; 9] = names();\n", "")), 0);
        let gated = inner.replace("const NAMES: [&str; 9] = names", "#[cfg(windows)]\nconst NAMES: [&str; 9] = names");
        assert_eq!(found(&gated), 0, "other builds read the outer list");
        // A crate root has no module name.
        let root = format!("{list}#[test]\nfn t() {{\nassert_eq!(crate::NAMES.len(), 9);\n}}\n");
        for path in ["crates/x/tests/names.rs", "crates/x/tests/it/main.rs", "crates/x/src/bin/tests_of_names.rs"] {
            assert_eq!(hits_in(path, &root), [], "{path}");
            assert_eq!(hits_in(path, &root.replace("crate::NAMES", "other::NAMES")).len(), 1, "{path}");
        }
        let shared = root.replace("crate::NAMES", "crate::common::NAMES");
        assert_eq!(hits_in("crates/x/tests/common/mod.rs", &shared), []);
    }

    #[test]
    fn a_file_that_a_path_attribute_loads_can_have_any_module_name() {
        let path = "crates/x/src/names/tests.rs";
        let list = format!("const NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9));
        let found = |src: &str, alternate: bool| {
            let alternate_modules = alternate.then(|| path.to_owned()).into_iter().collect();
            let ctx = Ctx { alternate_modules, ..Ctx::default() };
            lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "counted-rows").count()
        };
        let asserted = |name: &str| format!("mod a {{\n{list}}}\nfn t() {{\nassert_eq!({name}.len(), 9);\n}}\n");
        let elsewhere = asserted("crate::cases::a::NAMES");
        assert_eq!((found(&elsewhere, true), found(&elsewhere, false)), (0, 1));
        assert_eq!(found(&asserted("crate::cases::b::NAMES"), true), 1, "a list of another inline module");
        assert_eq!(found(&asserted("crate::NAMES"), true), 1, "a list of the crate root");
        let of_file = format!("{list}fn t() {{\nassert_eq!(crate::NAMES.len(), 9);\n}}\n");
        assert_eq!((found(&of_file, true), found(&of_file, false)), (0, 1), "a crate root that includes the file");
    }

    #[test]
    fn an_assertion_about_a_later_local_of_the_same_name_does_not_count() {
        let after = |code: &str| hits(&format!("fn t() {{\nlet names: [&str; 9] = [{}];\n{code}\n}}\n", rows("\"a\"", 9))).len();
        for code in [
            "let names = other();\nassert_eq!(names.len(), 9);",
            "for names in lists { assert_eq!(names.len(), 9); }",
            "lists.iter().for_each(|names| assert_eq!(names.len(), 9));",
            "fn check(names: &[&str]) { assert_eq!(names.len(), 9); }",
        ] {
            assert_eq!(after(code), 1, "{code}");
        }
        for code in [
            "{ let names = other(); }\nassert_eq!(names.len(), 9);",
            "#[cfg(windows)]\nlet names = other();\nassert_eq!(names.len(), 9);",
            "for name in names { assert_eq!(names.len(), 9); }",
            "fn check(names: &[&str]) {}\nassert_eq!(names.len(), 9);",
        ] {
            assert_eq!(after(code), 0, "{code}");
        }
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

        let cases = "crates/x/src/cases.rs";
        let read = |path: &str| (path == "crates/x/src/lib.rs").then(|| "#[cfg(test)]\nmod cases;\n".to_owned());
        let ctx = Ctx { module_cfgs: module_cfgs(&[cases.to_owned()], &read, &Overrides::new()), ..Ctx::default() };
        for path in ["crates/x/src/tests.rs", cases] {
            for (cfg, count) in [("not(test)", 0), ("any()", 0), ("unix", 1), ("test", 1)] {
                for src in [format!("#[cfg({cfg})]\n{list}"), format!("#[cfg({cfg})]\nmod inner {{\n{list}}}\n")] {
                    let found = lint_file(path, &src, &ctx).into_iter().filter(|h| h.rule.id() == "counted-rows").count();
                    assert_eq!(found, count, "{path}: {src}");
                }
            }
        }
    }

    #[test]
    fn a_file_that_only_test_builds_load_is_test_code() {
        let list = format!("const NAMES: [&str; 9] = [{}];\n", rows("\"a\"", 9));
        for (declared, count) in [
            ("#[cfg(test)]\nmod cases;\n", 1),
            ("#[cfg(all(test, unix))]\nmod cases;\n", 1),
            ("mod cases;\n", 0),
            ("#[cfg(unix)]\nmod cases;\n", 0),
            ("#[cfg(any(test, feature = \"cases\"))]\nmod cases;\n", 0),
            ("#[cfg(any())]\nmod cases;\n", 0),
        ] {
            let path = "crates/x/src/cases.rs";
            let read = |p: &str| (p == "crates/x/src/lib.rs").then(|| declared.to_owned());
            let ctx = Ctx { module_cfgs: module_cfgs(&[path.to_owned()], &read, &Overrides::new()), ..Ctx::default() };
            let found = lint_file(path, &list, &ctx).into_iter().filter(|h| h.rule.id() == "counted-rows").count();
            assert_eq!(found, count, "{declared}");
        }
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
