//! The `untargeted-field` rule: a number field that shows a value of the selection and does not say which
//! selection it edits.
//!
//! `NumberField::length(tl!("W"), Bind::given(Some(w)), lengths).show(ui)` keeps what the user has typed and
//! not entered while the panel shows it. When another object is selected in between, Enter gives the
//! value to that object. With `.edit_target(selection_target(app))` the field drops the value.
//!
//! The rule reads the code of the desktop app that ships, without its dialogs, which keep the selection
//! while they are open. In a file that applies edits as gestures ([`gestures`]), as the panels do for a
//! value of the document, it reports each `NumberField` made with `Bind::given`, and each `size_field`,
//! in a function that names no `edit_target`. A function that returns the field is left out, since its
//! caller can set the target. The rule does not read a file that only sets options of a tool or a panel,
//! and it does not find a field without a target in a function that gives one to another field.

use std::sync::OnceLock;

use super::flow::{arguments, path_start};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, item_at, mask, matching, norm, words};

/// The file with the functions that apply the edits of a field to the document.
const EDITS: &str = include_str!("../../../crates/ui-egui/src/edits.rs");

/// The desktop app's code, and the folders and files in it that hold dialogs.
const APP: &str = "crates/ui-egui/src/";
const DIALOGS: [&str; 3] = ["dialogs/", "dialogs.rs", "prefs_dialog"];

/// The functions of `edits.rs` that apply the edits of a field to the document, each as one undo step.
pub(super) fn gestures() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| names_in(EDITS))
}

/// The names of the functions in `src` that begin with `apply_`.
fn names_in(src: &str) -> Vec<String> {
    let m = mask(src);
    let functions = words(&m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(&m, at));
    functions.map(|(name, ..)| String::from_utf8_lossy(name).into_owned()).filter(|name| name.starts_with("apply_")).collect()
}

/// Whether the file holds code of the desktop app outside its dialogs.
pub(super) fn in_panel(path: &str) -> bool {
    path.strip_prefix(APP).is_some_and(|place| !DIALOGS.iter().any(|dialog| place.starts_with(dialog)))
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !in_panel(file.path) || !gestures().iter().any(|name| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let calls = calls_at(m, 0, m.len());
    if !calls.iter().any(|(_, name, method)| !method && gestures().contains(name)) {
        return vec![];
    }
    let functions: Vec<_> =
        words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at).map(|(.., open, close)| (at, open, close))).collect();
    let mut hits = vec![];
    for (at, name, method) in &calls {
        if *method || !makes_given_field(m, *at, name) {
            continue;
        }
        let around = functions.iter().filter(|(_, open, close)| (*open..*close).contains(at)).max_by_key(|(_, open, _)| *open);
        let Some(&(start, open, close)) = around else { continue };
        if returns_field(m, start, open) || !words(m, b"edit_target", open, close).is_empty() {
            continue;
        }
        let note = "a value typed here and not entered goes to the next selection";
        hits.push(file.hit(*at, Rule::UntargetedField, "", note.to_owned()));
    }
    hits
}

/// Whether the call of `name` at `at` makes a number field that shows a value it is given.
fn makes_given_field(m: &[u8], at: usize, name: &str) -> bool {
    match name {
        "new" | "length" | "named" => {
            norm(&m[path_start(m, at)..at]).ends_with("NumberField::")
                && arguments(m, at).into_iter().any(|(from, to)| {
                    norm(&m[from..to]).split_once('(').is_some_and(|(path, _)| path == "Bind::given" || path.ends_with("::Bind::given"))
                })
        }
        "size_field" => norm(&m[path_start(m, at)..at]).ends_with("fields::"),
        _ => false,
    }
}

/// Whether the function whose `fn` is at `start` and whose body opens at `open` returns a number field.
fn returns_field(m: &[u8], start: usize, open: usize) -> bool {
    // The parameters open at the first `(` outside the generics, whose bounds can hold some too.
    let mut angles = 0usize;
    let params = (start..open).find(|&at| {
        match m[at] {
            b'<' => angles += 1,
            b'>' if m[at - 1] != b'-' => angles = angles.saturating_sub(1),
            _ => {}
        }
        m[at] == b'(' && angles == 0
    });
    let Some(close) = params.and_then(|at| matching(m, at)) else { return false };
    // A bound can name the type too: `where F: FnOnce(NumberField)`.
    let end = words(m, b"where", close, open).first().copied().unwrap_or(open);
    !words(m, b"NumberField", close, end).is_empty()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, counts_unchanged, finish, lint_file, parse_diff, touches};
    use super::{Hit, names_in};

    const PANEL: &str = "crates/ui-egui/src/panels/fold.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "untargeted-field").collect()
    }

    /// A panel that shows `field` and applies its edits as a gesture.
    fn panel(field: &str) -> String {
        format!(
            "fn show(app: &mut App, ui: &mut Ui) {{\n    let edit =\n        {field}\n            .show(ui).edit;\n    apply_edits(app, &edit, EditPath::Scope, |app, v, _| set(app, v));\n}}\n"
        )
    }

    const LENGTH: &str = "NumberField::length(tl!(\"W\"), Bind::given(Some(w)), lengths).range(0.0..=9.0)";

    #[test]
    fn a_field_without_a_target_is_reported_where_edits_are_gestures() {
        for field in [
            LENGTH,
            "NumberField::new(tl!(\"Angle\"), Bind::given(angle)).unit(\"°\")",
            "craft::ui::text::NumberField::new(\n            tl!(\"Angle\"),\n            Bind::given(angle),\n        )",
            "NumberField::named(tl!(\"Angle\"), Bind::given(angle))",
            "NumberField::new(tl!(\"Angle\"), craft::ui::contract::Bind::given(angle))",
            "fields::size_field(ui, tl!(\"Corner Radius\"), Some(r), lengths)",
        ] {
            let lines: Vec<usize> = hits_in(PANEL, &panel(field)).iter().map(|h| h.line).collect();
            assert_eq!(lines, [3], "{field}");
        }
        // Another function's target is not this field's.
        let other = format!("{}fn other(ui: &mut Ui) {{\n    field.edit_target(1).show(ui);\n}}\n", panel(LENGTH));
        assert_eq!(hits_in(PANEL, &other).len(), 1);
    }

    #[test]
    fn each_function_that_applies_an_edit_is_a_gesture() {
        for gesture in ["apply_edits", "apply_event", "apply_number", "apply_number_event", "apply_scoped_number"] {
            let src = panel(LENGTH).replace("apply_edits(", &format!("{gesture}("));
            assert_eq!(hits_in(PANEL, &src).iter().map(|hit| hit.line).collect::<Vec<_>>(), [3], "{gesture}");
        }
        let src = "pub(crate) fn apply_edits<V: Clone>(\n    edit: &Edit<V>,\n    mut apply: impl FnMut(V),\n) {\n    apply_all(edit);\n}\n\n\
                   fn applied() {}\n\n// fn apply_old() {}\nfn apply_angle(v: f64) {}\n";
        assert_eq!(names_in(src), ["apply_edits", "apply_angle"]);
    }

    #[test]
    fn deleting_a_target_reports_the_unchanged_constructor() {
        let field = format!("{LENGTH}\n            .fixed_decimals(1)");
        let target = "            .edit_target(target)\n";
        let before = panel(&format!("{field}\n{}", target.trim_end()));
        let after = before.replace(target, "");
        assert_eq!(after, panel(&field));
        assert_eq!(hits_in(PANEL, &before), []);
        let diff = format!("diff --git a/{PANEL} b/{PANEL}\n--- a/{PANEL}\n+++ b/{PANEL}\n@@ -5 +4,0 @@\n-{target}");
        let changed = parse_diff(&diff, &|_, _| false);
        assert_eq!(changed[PANEL], Some([4, 5].into_iter().collect()));
        let hits = hits_in(PANEL, &after);
        assert_eq!(hits.iter().map(|hit| hit.line).collect::<Vec<_>>(), [3]);
        assert!(!touches(&hits[0], changed[PANEL].as_ref()));
        assert!(counts_unchanged(&hits[0]));
    }

    #[test]
    fn a_field_with_a_target_or_of_its_own_value_is_not_reported() {
        for field in [
            format!("{LENGTH}.edit_target(target)"),
            "NumberField::new(tl!(\"Angle\"), Bind::bound(&mut angle))".to_owned(),
            "Slider::new(Bind::given(angle), 0.0..=9.0)".to_owned(),
            "size_field(app, ui)".to_owned(),
        ] {
            assert_eq!(hits_in(PANEL, &panel(&field)), [], "{field}");
        }
        let built = format!("fn width(w: f64, lengths: LengthUnits) -> NumberField<'static> {{\n    {LENGTH}\n}}\n{}", panel("width(w, lengths)"));
        assert_eq!(hits_in(PANEL, &built), [], "the caller can set the target");
        // A function that only takes one that returns a field shows its own.
        for signature in [
            "fn show<F>(app: &mut App, ui: &mut Ui, f: F) where F: Fn(f64) -> NumberField<'static> {",
            "fn show<F: Fn(f64) -> NumberField<'static>>(app: &mut App, ui: &mut Ui, f: F) {",
            "fn show(app: &mut App, ui: &mut Ui, f: &dyn Fn(f64) -> NumberField<'static>) {",
        ] {
            let src = panel(LENGTH).replace("fn show(app: &mut App, ui: &mut Ui) {", signature);
            assert_eq!(hits_in(PANEL, &src).len(), 1, "{signature}");
        }
    }

    #[test]
    fn dialogs_tool_options_other_crates_and_tests_are_not_read() {
        let src = panel(LENGTH);
        assert_eq!(hits_in(PANEL, &src).len(), 1);
        for path in ["crates/ui-egui/src/dialogs/fold.rs", "crates/ui-egui/src/prefs_dialog/rows.rs", "crates/ui-dialogs/src/fold.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        let options = src.replace("apply_edits(", "set_option(");
        assert_eq!(hits_in(PANEL, &options), [], "an option of a tool");
        assert_eq!(hits_in(PANEL, &format!("use crate::edits::apply_edits;\n{options}")), [], "the import has no call");
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_says_what_to_add_and_takes_a_reason() {
        let src = panel(LENGTH);
        let failed = finish(&hits_in(PANEL, &src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("untargeted-field") && failed.contains("edit_target"), "{failed}");
        let allowed = src.replace("        NumberField", "        // test-lint: allow untargeted-field a preference\n        NumberField");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(PANEL, &allowed), []);
    }
}
