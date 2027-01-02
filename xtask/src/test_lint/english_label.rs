//! The `english-label` rule: a menu or a radio row that shows the English `label()` of its choices.
//!
//! The `label()` of a type outside the interface, such as `Dither::label`, gives an English text. The interface
//! translates it with `tl!(d.label())`. Without that, the choice stays English in every language.
//!
//! In the code of the interface that ships, the rule reports a `label()` call in the choices of a
//! `ParamKind::choice`, `ParamKind::radio` or `ParamKind::radio_with_details`, and in the label of an
//! `Entry::new`. It also reports one in the value of a local that is the whole argument (`formats`,
//! `entries.collect()`).
//!
//! A direct label chain allows [`COPIES`]. A chain around a wrapped label also allows [`PRESERVES`].
//!
//! Not reported:
//! - a label passed to a macro other than `vec!` or to a call outside [`CARRIERS`];
//! - a label followed by an operator or a method outside the applicable allowlist;
//! - a label in a semicolon-terminated statement inside a block;
//! - the first value of a tuple, which is the id of the choice;
//! - a label in a local initializer when the binding uses `let mut`;
//! - a label inside an index expression;
//! - any label in a file that has a `label` function with a `tl!` of its own, which can be the one that is called.
//!
//! The rule does not find `Dither::label` passed on as a function, a label that comes from a table
//! (`TILE_LABELS`), or a local that only a part of the argument uses.

use std::collections::BTreeSet;

use super::flow::{Callable, Source, Span, arguments, binding, block_expression, callables, receiver, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, calls_at, char_before, contains, enclosing_open, ident_char, is_ident, matching, name_at, norm, skip_turbofish, skip_ws,
    split_args, turbofish_head, words,
};

/// The crates of the interface, which translate what they show.
const INTERFACE: &str = "crates/ui-";

/// Methods that copy or convert a direct label without changing its text.
const COPIES: &[&[u8]] = &[b"clone", b"into", b"to_owned", b"to_string"];

/// Calls whose argument can become the label unchanged.
const CARRIERS: &[&[u8]] = &[
    b"Some",
    b"chain",
    b"extend",
    b"filter_map",
    b"flat_map",
    b"from",
    b"map",
    b"map_or",
    b"map_or_else",
    b"once",
    b"push",
    b"then",
    b"then_some",
    b"unwrap_or",
    b"unwrap_or_else",
];

/// Methods that can pass through a wrapped label unchanged, in addition to [`COPIES`].
const PRESERVES: &[&[u8]] = &[
    b"chain",
    b"cloned",
    b"collect",
    b"copied",
    b"expect",
    b"filter",
    b"into_iter",
    b"iter",
    b"ok",
    b"rev",
    b"skip",
    b"take",
    b"to_vec",
    b"unwrap",
    b"unwrap_or",
    b"unwrap_or_default",
    b"unwrap_or_else",
];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with(INTERFACE) || !contains(&file.m, b"label") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let calls = calls_at(&m, 0, m.len());
    let shown: Vec<Span> = calls.iter().filter(|(_, _, method)| !method).filter_map(|(at, name, _)| labels_of(&m, *at, name)).collect();
    if shown.is_empty() {
        return vec![];
    }
    let all = callables(&m);
    if all.iter().any(|c| c.name == "label" && contains(&m[c.body.0..c.body.1], b"tl!")) {
        return vec![];
    }
    let mut found = BTreeSet::new();
    for argument in shown {
        let span = value_of_local(&m, &all, argument).unwrap_or(argument);
        found.extend(words(&m, b"label", span.0, span.1).into_iter().filter(|&at| is_shown(&m, span, at)));
    }
    let hit = |at: usize| {
        let (from, to) = receiver(&m, at);
        let note = format!("`{}.label()` is shown in English", norm(&m[from..to]));
        Hit { column: file.lines.column(at), ..file.hit(at, Rule::EnglishLabel, "", note) }
    };
    found.into_iter().map(hit).collect()
}

/// The argument with the labels, when the call at `at` makes the choices of a row or an entry of a menu.
fn labels_of(m: &[u8], at: usize, name: &str) -> Option<Span> {
    let (owner, index) = match name {
        "new" => ("Entry", 1),
        "choice" | "radio" | "radio_with_details" => ("ParamKind", 0),
        _ => return None,
    };
    // The type can have its arguments written out: `Entry::<Mode>::new(…)`.
    let of_type = turbofish_head(m[..at].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end());
    let named = of_type.strip_suffix(owner.as_bytes()).is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)));
    named.then(|| arguments(m, at).get(index).copied()).flatten()
}

/// The value of the local that is the whole argument, also in `entries.collect()` and in a copy of it.
fn value_of_local(m: &[u8], all: &[Callable], argument: Span) -> Option<Span> {
    let (from, to) = unborrowed(m, argument);
    let text = norm(&m[from..to]);
    let collected = text.split_once(".collect").and_then(|(name, tail)| {
        let tail = tail.as_bytes();
        (&tail[skip_turbofish(tail, 0)..] == b"()").then_some(name)
    });
    let name = collected.or_else(|| [".clone()", ".to_vec()"].iter().find_map(|end| text.strip_suffix(end))).unwrap_or(&text);
    if name.is_empty() || !name.bytes().all(is_ident) {
        return None;
    }
    let (bound, Some(Source::Let(value))) = binding(m, all, name, from)? else { return None };
    let (start, end) = name_at(m, bound + b"let".len());
    (&m[start..end] == name.as_bytes()).then_some(value)
}

/// Whether the `label` at `at` is a call whose text is shown as it is, inside the expression `span`.
fn is_shown(m: &[u8], (from, to): Span, at: usize) -> bool {
    is_kept(m, at, to).unwrap_or(false) && is_carried(m, (from, to), at)
}

/// Whether the `label` at `at` is a method call without arguments, and nothing but [`COPIES`] comes after it in
/// its expression, which ends by `to`.
fn is_kept(m: &[u8], at: usize, to: usize) -> Option<bool> {
    let open = skip_ws(m, at + b"label".len());
    if !m[..at].trim_ascii_end().ends_with(b".") || m.get(open) != Some(&b'(') || !arguments(m, at).is_empty() {
        return Some(false);
    }
    goes_on(m, open, to, |name| COPIES.contains(&name))
}

/// Whether nothing but calls of the methods that `passes` accepts comes after the bracket at `open` in its
/// expression, which ends by `to`: no other method, no operator and no block of an `if`.
fn goes_on(m: &[u8], open: usize, to: usize, passes: impl Fn(&[u8]) -> bool) -> Option<bool> {
    let mut next = skip_ws(m, matching(m, open)? + 1);
    while next < to && matches!(m[next], b'.' | b'?') {
        if m[next] == b'?' {
            next = skip_ws(m, next + 1);
            continue;
        }
        let (name, end) = name_at(m, next + 1);
        let open = skip_turbofish(m, skip_ws(m, end));
        if !passes(&m[name..end]) || m.get(open) != Some(&b'(') {
            return Some(false);
        }
        next = skip_ws(m, matching(m, open)? + 1);
    }
    Some(next >= to || matches!(m[next], b')' | b']' | b'}' | b',' | b';'))
}

/// Whether each enclosing expression between `at` and `from` can pass through the label unchanged.
fn is_carried(m: &[u8], (from, to): Span, at: usize) -> bool {
    let mut inner = at;
    while let Some(open) = enclosing_open(m, inner).filter(|&open| open >= from) {
        let child = inner;
        inner = open;
        let head = m[..open].trim_ascii_end();
        // `tl!(…)` and `tl! { … }`.
        let called = head.strip_suffix(b"!").unwrap_or(head);
        let name = &called[called.len() - called.iter().rev().take_while(|&&c| is_ident(c)).count()..];
        if called.len() < head.len() && name != b"vec" {
            return false;
        }
        if m[open] == b'{' {
            if !is_block_value(m, open, child, to) {
                return false;
            }
            continue;
        }
        if !goes_on(m, open, to, preserves).unwrap_or(false) {
            return false;
        }
        if m[open] == b'[' {
            if char_before(head, head.len()).is_some_and(|c| ident_char(c) || matches!(c, ')' | ']' | '?')) {
                return false;
            }
            continue;
        }
        let carries = if name.is_empty() { !is_id(m, open, at) } else { name == b"vec" || CARRIERS.contains(&name) };
        if !carries {
            return false;
        }
    }
    true
}

fn preserves(name: &[u8]) -> bool {
    COPIES.contains(&name) || PRESERVES.contains(&name)
}

/// Whether `child` is in the value of the block and any following method chain preserves it.
fn is_block_value(m: &[u8], open: usize, child: usize, to: usize) -> bool {
    let Some(close) = matching(m, open) else { return false };
    if super::statement_end(&m[..close], child) != close {
        return false;
    }
    let next = skip_ws(m, close + 1);
    match &m[next..] {
        [b'.' | b'?', ..] => goes_on(m, open, to, preserves).unwrap_or(false),
        [b'=' | b'!' | b'<' | b'>', b'=', ..] | [b'+', ..] => false,
        // After a `match` arm that ends with the block, a `<` starts the next pattern (`<Mode as Kind>::FIRST => …`).
        [b'<' | b'>', ..] => block_expression(m, open).is_some_and(|(from, _)| m[..from].trim_ascii_end().ends_with(b"=>")),
        _ => true,
    }
}

/// Whether `at` is in the first of several values of the tuple that opens at `open`.
fn is_id(m: &[u8], open: usize, at: usize) -> bool {
    let values = matching(m, open).map_or(vec![], |close| split_args(m, open + 1, close));
    values.len() > 1 && values[0].0 <= at && at < values[0].1
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "english-label").collect()
    }

    /// The lines of the hits in a function of a dialog with `body`, which starts on line 2.
    fn lines(body: &str) -> Vec<usize> {
        let src = format!("fn rows(offered: &[Mode]) {{\n    {body}\n}}\n");
        hits_in("crates/ui-dialogs/src/rows.rs", &src).iter().map(|h| h.line).collect()
    }

    const CHOICE: &str = "ParamKind::choice(Mode::ALL.iter().map(|m| (m.id().to_string(), m.label().into())).collect(), None);";

    #[test]
    fn an_english_label_of_a_choice_is_reported() {
        for (body, line) in [
            (CHOICE, 2),
            ("ParamKind::radio(vec![(\"a\".into(), Mode::A.label().into())], None);", 2),
            ("ParamKind::radio_with_details(vec![(\"a\".into(), Mode::A.label().into(), None)], None);", 2),
            ("let modes = Mode::ALL.map(|m| Entry::new(m, m.label()));", 2),
            ("let modes = Mode::ALL.map(|m| Entry::<Mode>::new(m, m.label()));", 2),
            ("let modes = Mode::ALL.map(|m| craft::ui::Entry::new(m, m.label()));", 2),
            ("offered.iter().map(|m| Entry::new(m.id().to_string(), Label::from(m.label()))).collect()", 2),
            ("let modes = Mode::ALL.map(|m| {\n        let label = m.label();\n        Entry::new(m, label)\n    });", 3),
            ("let list = Mode::ALL.map(|m| (m.id().to_string(), m.label().into())).to_vec();\n    ParamKind::choice(list, None);", 2),
            ("let list = Mode::ALL.iter().map(|m| (m.id(), m.label().into()));\n    ParamKind::choice(list.collect(), None);", 2),
            ("let entries = Mode::ALL.iter().map(|m| (m.id(), m.label().into()));\n    ParamKind::choice(entries.collect::<Vec<_>>(), None);", 2),
            ("Entry::new(id, shown.map(|m| m.label()).unwrap_or_default());", 2),
            ("Entry::new(id, if on { m.label() } else { tl!(\"Off\") });", 2),
            ("Entry::new(id, { let mode = selected(); mode.label() });", 2),
            ("Entry::new(id, match on { true => { prepare(); m.label() } false => tl!(\"Off\"), });", 2),
            ("Entry::new(id, match n { 0 => { m.label() } 1 => tl!(\"One\"), _ => tl!(\"Other\"), });", 2),
            ("Entry::new(id, match on { true => { m.label() } _ => tl!(\"Off\"), });", 2),
            ("Entry::new(id, match on { (true,) => { m.label() } (false,) => tl!(\"Off\"), });", 2),
            ("Entry::new(id, match on { &true => { m.label() } &false => tl!(\"Off\"), });", 2),
            ("Entry::new(id, match on { true => { m.label() } | false => tl!(\"Off\"), });", 2),
            ("Entry::new(id, match n { 0 => { m.label() } <Mode as Kind>::LAST => tl!(\"Last\"), _ => tl!(\"Other\"), });", 2),
            (
                "Entry::new(id, match n { 0 => if on { tl!(\"On\") } else { m.label() } <Mode as Kind>::LAST => tl!(\"Last\"), _ => tl!(\"Other\"), });",
                2,
            ),
            ("Entry::new(id, match n { 0 => unsafe { m.label() } <Mode as Kind>::LAST => tl!(\"Last\"), _ => tl!(\"Other\"), });", 2),
            ("let list = Mode::ALL.map(|m| (m.id(), m.label().into())).into_iter().collect::<Vec<_>>();\n    ParamKind::choice(list, None);", 2),
            // Over several lines, the hit is on the line of the label.
            (
                "ParamKind::choice(\n        Mode::ALL\n            .iter()\n            .map(|m| (m.id(), m.label().into()))\n            .collect(),\n        None,\n    );",
                5,
            ),
        ] {
            assert_eq!(lines(body), [line], "{body}");
        }
        let two = "ParamKind::choice(vec![(\"a\".into(), a.label().into()), (\"b\".into(), b.label().into())], None);";
        assert_eq!(lines(two), [2, 2]);
    }

    #[test]
    fn a_label_that_is_translated_or_not_shown_is_not_reported() {
        for body in [
            "ParamKind::choice(Mode::ALL.iter().map(|m| (m.id().to_string(), tl!(m.label()).into())).collect(), None);",
            "Mode::ALL.map(|m| Entry::new(m, tl! { m.label() }));",
            "Mode::ALL.map(|m| Entry::new(m, tl![m.label()]));",
            "Mode::ALL.map(|m| Entry::new(m, crate::i18n::t(m.label())));",
            "Entry::new(id, Some(mode.label()).map(crate::i18n::t).unwrap_or_default());",
            "Entry::new(id, { let english = mode.label(); tl!(english) });",
            "Mode::ALL.map(|m| Entry::new(m, word(m.label())));",
            "Entry::new(id, localized[m.label()]);",
            "let mut options = Mode::ALL.map(|m| (m.id(), m.label())).to_vec();\n    for o in &mut options { o.1 = tl!(o.1); }\n    ParamKind::choice(options, None);",
            // The label is also the id of the choice.
            "ParamKind::choice(Unit::ALL.iter().map(|u| (u.label().to_string(), tl!(u.label()).into())).collect(), None);",
            "ParamKind::radio_with_details(vec![(Mode::A.label().into(), tl!(\"A\").into(), None)], None);",
            "Unit::ALL.map(|u| Entry::new(u.label().to_string(), tl!(u.label())));",
            // Another text is made of it, or the choice depends on it.
            "Mode::ALL.map(|m| Entry::new(m, m.label().replace('a', \"b\")));",
            "Mode::ALL.map(|m| Entry::new(m, if m.label() == NONE { tl!(\"None\") } else { name(m) }));",
            "Entry::new(id, if { mode.label() } == key { tl!(\"Known\") } else { tl!(\"Other\") });",
            "Entry::new(id, if { mode.label() } < key { tl!(\"Known\") } else { tl!(\"Other\") });",
            "Entry::new(id, if { mode.label() } > key { tl!(\"Known\") } else { tl!(\"Other\") });",
            "Entry::new(id, match n { _ if unsafe { mode.label() } < key => tl!(\"Known\"), _ => tl!(\"Other\") });",
            "Entry::new(id, if modes.iter().map(|m| m.label()).any(|s| s == key) { tl!(\"Known\") } else { tl!(\"Other\") });",
            "Entry::new(id, if [a.label(), b.label()].contains(&key) { tl!(\"Known\") } else { tl!(\"Other\") });",
            "Entry::new(id, if shown.map(|m| m.label()) == Some(key) { tl!(\"Known\") } else { tl!(\"Other\") });",
            // The rows get their labels from a function that can translate them.
            "let list = Mode::ALL.map(|m| (m.id(), m.label()));\n    ParamKind::choice(options(&list), None);",
            // Not a menu, and a control with a label.
            "HelpEntry::new(id, m.label());\n    Entry::new(id, tl!(\"All\")).label(m.label());",
            "Slider::new(value, 0.0..=1.0).label(name);",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn a_label_function_that_translates_is_left_out() {
        let label =
            |text: &str| format!("impl Mode {{\n    fn label(self) -> &'static str {{\n        {text}\n    }}\n}}\nfn rows() {{\n    {CHOICE}\n}}\n");
        let lines = |src: &str| hits_in("crates/ui-egui/src/panels/modes.rs", src).iter().map(|h| h.line).collect::<Vec<_>>();
        assert_eq!(lines(&label("tl!(\"All\")")), [0; 0]);
        assert_eq!(lines(&label("\"All\"")), [7]);
        assert_eq!(lines(&label("tl_later!(\"All\")")), [7], "`tl_later!` keeps the text in English");
    }

    #[test]
    fn only_the_interface_that_ships_is_read_and_an_allow_comment_counts() {
        let src = format!("fn rows() {{\n    {CHOICE}\n}}\n");
        let found = hits_in("crates/ui-egui/src/dialogs/rows.rs", &src);
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(2, "`m.label()` is shown in English")]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("english-label") && failed.contains("tl!("), "{failed}");
        for path in ["crates/engine/src/rows.rs", "crates/ui-egui/src/dialogs/tests.rs"] {
            assert_eq!(hits_in(path, &src).len(), 0, "{path}");
        }
        assert_eq!(hits_in("crates/ui-egui/src/dialogs/rows.rs", &format!("#[cfg(test)]\n{src}")).len(), 0);
        let allowed = src.replace("    ParamKind", "    // test-lint: allow english-label the names are file formats\n    ParamKind");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/ui-egui/src/dialogs/rows.rs", &allowed).len(), 0);
    }
}
