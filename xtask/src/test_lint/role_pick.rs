//! The `role-pick` rule: a test that takes a control by its place among all controls of its role.
//!
//! `fixture.by_role(Role::TAB).into_iter().next()` is the document tab until another part of the window has a
//! tab too. The test then clicks or measures the new one, and fails or passes for a reason that has nothing to
//! do with what it is about. The same holds for `last()`, `pop()` and `dialogs[0]`.
//!
//! The rule reports a pick by place from the list that [`LISTS`] give, in test code: on the call itself, or
//! on a local that keeps the list. It does not report:
//!
//! - a list that a `find`, a `filter` or a `sort` works on first;
//! - a local whose `len()` the code around it reads, because `assert_eq!(tabs.len(), 1)` fails when a control is
//!   added, and says why;
//! - a check that there is one or none, `first().is_some()` or `first().is_none()`.

use super::fill_presence::repeats;
use super::flow::{arguments, binding, binds, callables, plain_let};
use super::{
    File, Hit, Rule, block_close, contains, in_regions, is_assignment, is_ident, matching, norm, skip_turbofish, skip_ws, statement_start, words,
};

/// The methods that list the controls of a role.
const LISTS: &[&str] = &["by_role", "with_role", ITERATOR];

/// The one of [`LISTS`] that gives an iterator.
const ITERATOR: &str = "query_all_by_role";

/// The methods that take one of a list by its place.
const PICKS: &[&str] = &["first", "last", "pop", "next", "next_back", "nth", "remove", "swap_remove"];

/// The methods that give the same controls in the same order.
const SAME: &[&str] = &["as_slice", "into_iter", "iter", "collect", "clone", "copied", "cloned", "rev"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !LISTS.iter().any(|list| contains(m, format!(".{list}(").as_bytes())) {
        return vec![];
    }
    let mut hits = vec![];
    let listed = LISTS.iter().flat_map(|list| words(m, list.as_bytes(), 0, m.len()).into_iter().map(move |at| (at, *list)));
    for (at, list) in listed {
        if !m[..at].trim_ascii_end().ends_with(b".") || !in_regions(&file.regions, at) || arguments(m, at).len() != 1 {
            continue;
        }
        let Some(close) = matching(m, skip_ws(m, at + list.len())) else { continue };
        let (end, is_list) = same_list(m, close + 1, list != ITERATOR);
        // An iterator in a local gives its entries one by one.
        let place = if is_list && m.get(end) == Some(&b';') { of_local(m, at, end) } else { pick(m, end).map(|how| (end, how)) };
        let Some((place, how)) = place else { continue };
        let role = norm(&m[skip_ws(m, at + list.len())..=close]);
        let role = role.rsplit("::").next().unwrap_or_default().trim_matches(['(', ')']).to_owned();
        let note = format!("takes one of the controls with the role `{role}` by its place, `{how}`");
        let mut hit = file.hit(at, Rule::RolePick, file.test_at(at), note);
        hit.last = file.lines.of(place);
        hits.push(hit);
    }
    hits.sort();
    hits
}

/// Where the calls of [`SAME`] after `end` stop, and whether the value is a list there, not an iterator. `list` is
/// whether it is one at `end`.
fn same_list(m: &[u8], end: usize, mut list: bool) -> (usize, bool) {
    let mut at = skip_ws(m, end);
    while let Some((name, open)) = method(m, at).filter(|(name, _)| SAME.contains(&name.as_str())) {
        let Some(close) = matching(m, open) else { break };
        list = match name.as_str() {
            "collect" => true,
            "as_slice" | "clone" => list,
            _ => false,
        };
        at = skip_ws(m, close + 1);
    }
    (at, list)
}

/// The name of the method that the code at `at` calls, `.name(…)`, and where its arguments open.
fn method(m: &[u8], at: usize) -> Option<(String, usize)> {
    let name = skip_ws(m, m.get(at).filter(|&&c| c == b'.').map(|_| at + 1)?);
    let end = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_turbofish(m, skip_ws(m, end));
    (m.get(open) == Some(&b'(')).then(|| (String::from_utf8_lossy(&m[name..end]).into_owned(), open))
}

/// How the code at `at` takes one entry of the list before it: `[0]` or `.last()`.
fn pick(m: &[u8], at: usize) -> Option<String> {
    if m.get(at) == Some(&b'[') {
        let text = norm(&m[at..=matching(m, at)?]);
        return text[1..text.len() - 1].bytes().all(|c| c.is_ascii_digit()).then_some(text);
    }
    let (name, open) = method(m, at).filter(|(name, _)| PICKS.contains(&name.as_str()))?;
    let close = matching(m, open)?;
    let number = norm(&m[open + 1..close]);
    let checks = method(m, skip_ws(m, close + 1)).is_some_and(|(next, _)| next == "is_none" || next == "is_some");
    (!checks && number.bytes().all(|c| c.is_ascii_digit())).then(|| format!(".{name}({number})"))
}

/// The first pick from the local that the statement with the list at `at`, which ends at `end`, gives its whole
/// value. `None` when the block gives the local another list, reads the length of the list, sorts it, or matches all
/// of it with a pattern.
fn of_local(m: &[u8], at: usize, end: usize) -> Option<(usize, String)> {
    let start = skip_ws(m, statement_start(m, 0, at));
    let (name, _) = m[start..].starts_with(b"let ").then(|| plain_let(m, start)).flatten()?;
    let mut uses: Vec<usize> = words(m, name.as_bytes(), end, block_close(m, end));
    // `let rows = named(rows);` gives the name to another list.
    if uses.iter().any(|&at| binds(m, at)) {
        let all = callables(m);
        let bound = |at: usize| binding(m, &all, &name, at).map(|(place, _)| place);
        let own = bound(end + 1);
        uses.retain(|&at| bound(at) == own);
    }
    // `rows = named(rows);` gives the local another list.
    if uses.iter().any(|&at| !binds(m, at) && is_assignment(m, skip_ws(m, at + name.len()))) {
        return None;
    }
    let is_counted = |&at: &usize| {
        let (next, _) = same_list(m, at + name.len(), true);
        let counts = ["len", "count", "sort", "retain"];
        method(m, next).is_some_and(|(method, _)| counts.iter().any(|count| method.starts_with(count)))
            // `match rows.as_slice() { [row] => … }`
            || contains(&m[at..next], b"as_slice") && pick(m, next).is_none()
            // `let [row] = rows[..] else { … }`
            || repeats(m, next, "[..]").is_some()
    };
    if uses.iter().any(is_counted) {
        return None;
    }
    uses.into_iter().find_map(|at| {
        let own = !matches!(m[..at].trim_ascii_end().last(), Some(b'.' | b':'));
        let (next, _) = same_list(m, at + name.len(), true);
        pick(m, next).filter(|_| own).map(|how| (next, how))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "role-pick").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_control_taken_by_its_place_is_reported() {
        for body in [
            // As they were in the tests of the interface.
            "let tab = bar.fixture.by_role(Role::TAB).into_iter().next().expect(\"the document tab\");",
            "let field = window.fixture.by_role(Role::TEXT_INPUT).pop().expect(\"the field shows\");",
            "let dialogs = h.fixture.by_role(craft::ui::contract::Role::DIALOG);\nlet line = line(&h);\n\
             assert!(dialogs[0].rect.contains_rect(line.rect), \"{:?} {:?}\", line.rect, dialogs[0].rect);",
            "let row = *tree.with_role(Role::ROW).last().unwrap();",
            "let row = tree\n    .with_role(Role::ROW)\n    .first()\n    .copied();",
            "let row = h.query_all_by_role(Role::Row).nth(2).unwrap();",
            "let rows: Vec<_> = h.query_all_by_role(Role::Row).collect();\nrows[1].click();",
            "let rows = h.query_all_by_role(Role::Row).collect::<Vec<_>>();\nrows.last().unwrap().click();",
            "let mut rows = tree.with_role(Role::ROW);\nlet row = rows.swap_remove(0);",
            "let rows = tree.with_role(Role::ROW);\nlet row = rows[0];\nlet rows = names(&tree);\nassert_eq!(rows.len(), 2);",
            "let rows = tree.with_role(Role::ROW);\nlet row = rows.as_slice()[0];",
            "let row = tree.with_role(Role::ROW)[0];",
            "let pick = || fixture.by_role(Role::TAB).into_iter().rev().next();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_control_found_by_what_it_is_or_a_counted_list_is_not_reported() {
        for body in [
            "let tabs = bar.fixture.by_role(Role::TAB);\nassert_eq!(tabs.len(), 1, \"the document tab\");\nlet tab = tabs[0];",
            "let tab = bar.fixture.by_role(Role::TAB).into_iter().find(|t| tree.name_of(t.node) == Some(\"Art\")).unwrap();",
            "let named = fixture.by_role(Role::TAB).into_iter().filter(|t| tree.name_of(t.node) == Some(name)).next();",
            "assert!(fixture.by_role(Role::DIALOG).first().is_none(), \"no dialog is open\");",
            "assert!(fixture.by_role(Role::DIALOG).last().is_some(), \"a dialog is open\");",
            "assert!(fixture.by_role(Role::DIALOG).is_empty());",
            "let tabs = fixture.by_role(Role::TAB);\nassert_eq!(tabs.iter().count(), 2);\nlet tab = tabs[1];",
            "let tabs = fixture.by_role(Role::TAB);\nassert!(matches!(tabs.as_slice(), [_]));\nlet tab = tabs[0];",
            "let mut rails = fx.by_role(Role::SLIDER);\nrails.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));\nlet top = rails[0];",
            "let found = tree.with_role(Role::ROW);\nlet [row] = found[..] else { panic!(\"{found:?}\") };",
            "let rows = tree.with_role(Role::ROW);\nlet rows = rows.into_iter().filter(is_named).collect::<Vec<_>>();\nlet row = rows[0];",
            "let mut rows = tree.with_role(Role::ROW);\nrows = rows.into_iter().filter(is_named).collect();\nlet row = rows[0];",
            "let rows = tree.with_role(Role::ROW);\nlet row = rows[index];",
            "let rows = tree.with_role(Role::ROW);\nlet row = names[0];\nshow(&rows, row);",
            "let rows = tree.with_role(Role::ROW);\nlet row = kept.rows[0];\nshow(&rows, row);",
            // An iterator that the test goes through.
            "let mut rows = h.query_all_by_role(Role::Row);\nwhile let Some(row) = rows.next() {\n    check(row);\n}",
            "let mut rows = tree.with_role(Role::ROW).into_iter();\nwhile let Some(row) = rows.next() {\n    check(row);\n}",
            // One control, or an error when there are more.
            "let dialog = h.get_by_role(Role::Dialog);\ndialog.first();",
            "let tab = by_role(&tree, Role::TAB).first().unwrap();",
            "let note = \"fixture.by_role(Role::TAB).pop()\";",
            "// fixture.by_role(Role::TAB).pop()",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let other = "let rows = tree.with_role(Role::ROW);\nshow(&rows);\n}\n#[test]\nfn u() {\nlet rows = list();\nlet row = rows[0];";
        assert_eq!(in_test(other), 0, "a list of another test");
        let ships = lint_file("crates/x/src/draw.rs", "fn draw() {\nlet tab = tree.with_role(Role::TAB).pop();\n}\n", &Ctx::default());
        assert_eq!(ships.len(), 0);
    }

    #[test]
    fn the_hit_is_the_list_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet dialogs = h.by_role(craft::Role::DIALOG);\nlet line = line(&h);\nlet r = dialogs[0].rect;\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(3, "t", "takes one of the controls with the role `DIALOG` by its place, `[0]`")]);
        assert!(touches(&found[0], Some(&[5].into())), "the pick");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("role-pick") && failed.contains("name_of"), "{failed}");
        let allowed = src.replace("let dialogs", "// test-lint: allow role-pick any dialog will do\nlet dialogs");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
