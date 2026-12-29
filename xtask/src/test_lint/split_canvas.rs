//! The `split-canvas` rule: a panel moved into the frame of the canvas.
//!
//! The canvas is protected: `permissions` in `crates/ui-egui/src/panel_docking.rs` gives it
//! `Permissions::PROTECTED`, which takes neither tabs nor splits. The layout refuses
//! `Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::Split(DockSide::Bottom))` on every side, and
//! nothing says so before the action runs. `DockPlacement::Edge` docks the panel at the side of the docked
//! area.
//!
//! In `crates/ui-egui` and the crates of its tests, the rule reports a call of [`CALLS`] with `CANVAS` or
//! `"canvas"` as the anchor and a `Split`, `SplitSized`, `Tab`, `Group` or `Column` placement written in
//! the call, including the functions that build them. A test of the refusal says so in an allow comment.

use super::flow::arguments;
use super::{File, Hit, Rule, calls_at, contains, norm, skip_ws, words};

/// The calls that take an anchor and a placement, with the place of the anchor among the arguments. The
/// placement comes after it.
const CALLS: &[(&str, usize)] = &[("move_beside", 1), ("open_at", 1), ("at", 0)];

/// The placements that a protected anchor refuses: the variants, and the functions that build them.
const REFUSED: &[&str] = &["Split(", "SplitSized{", "Tab{", "Group{", "Column{", "split_sized(", "tab(", "group(", "column("];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let canvas = b"\"canvas\"";
    if !file.path.starts_with("crates/ui-egui") || !contains(m, b"DockPlacement::") || !(contains(m, b"CANVAS") || contains(file.src, canvas)) {
        return vec![];
    }
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let Some(&(_, anchor)) = CALLS.iter().find(|(call, _)| !method && *call == name) else { continue };
        let args = arguments(m, at);
        let (Some(&(from, to)), Some(&(start, end))) = (args.get(anchor), args.get(anchor + 1)) else { continue };
        let literal = file.src[skip_ws(&m[..to], from)..to].starts_with(canvas);
        let placement = norm(&m[start..end]);
        let refused = placement.split_once("DockPlacement::").and_then(|(_, variant)| REFUSED.iter().find(|r| variant.starts_with(**r)));
        if let Some(refused) = refused.filter(|_| literal || !words(m, b"CANVAS", from, to).is_empty()) {
            let refused = refused.trim_end_matches(['(', '{']);
            let mut hit = file.hit(at, Rule::SplitCanvas, file.test_at(at), format!("the canvas refuses `DockPlacement::{refused}`"));
            hit.last = file.lines.of(end);
            hits.push(hit);
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, body: &str) -> Vec<Hit> {
        let src = format!("#[test]\nfn t() {{\n{body}\n}}\n");
        lint_file(path, &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "split-canvas").collect()
    }

    fn in_test(body: &str) -> usize {
        hits_in("crates/ui-egui/src/panel_docking/tests.rs", body).len()
    }

    #[test]
    fn a_panel_moved_into_the_frame_of_the_canvas_is_reported() {
        for body in [
            "let bottom = Action::move_beside(panel.clone(), CANVAS.to_owned(), DockPlacement::Split(DockSide::Bottom));",
            "let bottom = Action::move_beside(panel.clone(), \"canvas\".to_owned(), DockPlacement::Split(DockSide::Bottom));",
            "let bottom = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::SplitSized { zone: DockSide::Bottom, size, outer });",
            "let bottom = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::split_sized(DockSide::Bottom, size, outer));",
            "let tab = Action::move_beside(panel.clone(), CANVAS.to_owned(), craft::DockPlacement::tab(None));",
            "let tab = Action::move_beside(panel, crate::panels::CANVAS.into(), DockPlacement::Tab { before: None });",
            "let group = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::Group { below: true, height: None });",
            "let group = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::group(true, None));",
            "let column = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::Column { after: true });",
            "let column = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::column(true));",
            "let tab = Action::open_at(panel, CANVAS.to_owned(), DockPlacement::tab(None));",
            "let top = Action::move_group(panel, Target::at(CANVAS.to_owned(), DockPlacement::Split(DockSide::Top)));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_move_that_the_layout_can_take_is_not_reported() {
        for body in [
            "let bottom = Action::move_beside(panel.clone(), CANVAS.to_owned(), DockPlacement::Edge(DockSide::Bottom));",
            "let below = Action::move_beside(panel.clone(), \"color\".to_owned(), DockPlacement::Split(DockSide::Bottom));",
            "let below = Action::move_beside(CANVAS.to_owned(), \"color\".to_owned(), DockPlacement::Split(DockSide::Bottom));",
            "let item = items.at(CANVAS, DockPlacement::Split(DockSide::Bottom));",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let split = "let bottom = Action::move_beside(panel, CANVAS.to_owned(), DockPlacement::Split(DockSide::Bottom));";
        assert_eq!(hits_in("crates/x/src/tests.rs", split), [], "another app's canvas");
    }

    #[test]
    fn the_hit_is_the_call_and_takes_a_reason() {
        let body = "let bottom =\n    Action::move_beside(\n        panel,\n        CANVAS.to_owned(),\n        DockPlacement::Split(DockSide::Bottom),\n    );";
        let path = "crates/ui-egui/src/panel_docking/tests.rs";
        let found = hits_in(path, body);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "the canvas refuses `DockPlacement::Split`")]);
        assert!(touches(&found[0], Some(&[7].into())), "the line of the placement");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("split-canvas") && failed.contains("DockPlacement::Edge"), "{failed}");
        let allowed = body.replace("    Action", "    // test-lint: allow split-canvas the layout has to refuse it\n    Action");
        assert_ne!(body, allowed);
        assert_eq!(hits_in(path, &allowed), []);
    }
}
