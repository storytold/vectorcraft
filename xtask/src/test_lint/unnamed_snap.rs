//! The `unnamed-snap` rule: a tool whose hover snaps, and that does not name the object it snaps to.
//!
//! With Smart Guides › Object Highlighting on, the canvas outlines the object that `Tool::hover_object` gives.
//! The `hover_object` of the trait gives none, so a tool that leaves it out shows the label of the snap without
//! the outline.
//!
//! The rule reads the code of `crates/tools` that ships. In the `impl` blocks of a type that has an `impl Tool`
//! in the same file, it looks for a `hover` call on a field that holds a `DrawSnap`, and for a call of
//! `snap_reference_point` or `snap_reference_point_onto`. It reports each of them when the `impl Tool` has no
//! `hover_object`. A tool that snaps through a function that gets the `DrawSnap` as an argument, or through a
//! type of another file, is not found. The rule does not compare the `cfg` of `hover_object` with that of the snap.

use super::flow::{Span, is_declared, receiver, type_name};
use super::loops::shipped;
use super::types::{declared, fields};
use super::{File, Hit, Rule, calls_at, contains, matching, norm, words};

const REFERENCE_POINT: [&str; 2] = ["snap_reference_point", "snap_reference_point_onto"];

/// An `impl` block.
struct Block {
    /// The type that it is for.
    kind: String,
    /// Whether it is the `impl Tool` of the type.
    is_tool: bool,
    body: Span,
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let snaps = contains(file.src, b"DrawSnap") || contains(file.src, b"snap_reference_point");
    if !file.path.starts_with("crates/tools/src/") || !snaps {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let blocks = blocks(&m);
    let names_object = |block: &Block| words(&m, b"hover_object", block.body.0, block.body.1).into_iter().any(|at| is_declared(&m, at));
    let silent: Vec<&Block> = blocks.iter().filter(|block| block.is_tool && !names_object(block)).collect();
    let mut out = vec![];
    for tool in silent {
        let held = snap_fields(&m, &tool.kind);
        for block in blocks.iter().filter(|block| block.kind == tool.kind) {
            for (at, name, method) in calls_at(&m, block.body.0, block.body.1) {
                let on_field = || {
                    let (from, to) = receiver(&m, at);
                    let of = norm(&m[from..to]);
                    // `self.snap`, and `self.snap.borrow_mut()` of a cell.
                    of.strip_prefix("self.").is_some_and(|rest| held.iter().any(|field| rest.split('.').next() == Some(field.as_str())))
                };
                let is_hover = method && name == "hover" && on_field();
                if is_hover || REFERENCE_POINT.contains(&name.as_str()) {
                    out.push(file.hit(at, Rule::UnnamedSnap, "", format!("`{}` snaps here and has no `hover_object`", tool.kind)));
                }
            }
        }
    }
    out
}

/// The `impl` blocks of `m`.
fn blocks(m: &[u8]) -> Vec<Block> {
    let block = |at: usize| {
        // An `impl Fn()` in a type is no block.
        let before = m[..at].trim_ascii_end();
        if !before.last().is_none_or(|c| matches!(c, b';' | b'{' | b'}' | b']')) {
            return None;
        }
        let open = at + m[at..].iter().position(|&c| c == b'{')?;
        let is_tool =
            words(m, b"for", at, open).last().is_some_and(|&end| words(m, b"Tool", at, end).last().is_some_and(|&tool| is_end(m, tool, end)));
        Some(Block { kind: type_name(m, (at, open)), is_tool, body: (open, matching(m, open)?) })
    };
    words(m, b"impl", 0, m.len()).into_iter().filter_map(block).collect()
}

/// Whether the `Tool` at `tool` is the last name before the `for` at `end`.
fn is_end(m: &[u8], tool: usize, end: usize) -> bool {
    m[tool + "Tool".len()..end].trim_ascii().is_empty()
}

/// The fields of the struct `kind` whose type names a `DrawSnap`.
fn snap_fields(m: &[u8], kind: &str) -> Vec<String> {
    let own = declared(m).into_iter().filter(|(name, _)| name == kind).filter_map(|(_, open)| fields(m, open)).flatten();
    own.filter(|field| !words(m, b"DrawSnap", field.ty.at, field.ty.end).is_empty()).map(|field| field.name).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    const TOOL: &str = "crates/tools/src/cut.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unnamed-snap").collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in(TOOL, src).iter().map(|h| h.line).collect()
    }

    /// A tool whose `pointer` holds `body`, with `more` in its `impl Tool`.
    fn tool(body: &str, more: &str) -> String {
        format!(
            "struct CutTool {{\n    snap: crate::guides::DrawSnap,\n    kept: RefCell<DrawSnap>,\n    join: JoinEnds,\n}}\nimpl Tool for CutTool {{\n    fn pointer(&mut self) {{\n        {body};\n    }}\n{more}}}\n"
        )
    }

    const NAMED: &str =
        "    fn hover_object(&self, cx: &ToolContext, p: Point, _: Mods) -> Option<HoverTarget> {\n        self.snap.hover_object(cx, p)\n    }\n";

    #[test]
    fn a_hover_that_snaps_without_a_named_object_is_reported() {
        for body in [
            "self.snap.hover(cx, p, &[], None)",
            "self.snap\n            .hover(cx, p, &[], None)",
            "self.kept.borrow_mut().hover(cx, p, &[], None)",
            "let (at, guides) = snap_reference_point(cx, p)",
            "let at = crate::guides::snap_reference_point_onto(cx, p).0",
        ] {
            let found = lines(&tool(body, ""));
            assert_eq!(found.len(), 1, "{body}");
            assert!((8..=9).contains(&found[0]), "{body}: {found:?}");
            assert_eq!(lines(&tool(body, NAMED)), [0; 0], "{body}");
        }
    }

    #[test]
    fn a_helper_of_the_type_counts_as_its_hover() {
        let helper =
            "impl CutTool {\n    fn land(&mut self, cx: &ToolContext, p: Point) -> Point {\n        self.snap.hover(cx, p, &[], None)\n    }\n}\n";
        assert_eq!(lines(&format!("{helper}{}", tool("self.land(cx, p)", ""))), [3]);
        assert_eq!(lines(&format!("{helper}{}", tool("self.land(cx, p)", NAMED))), [0; 0]);
        // A type that is no tool, beside a tool that does not snap.
        let drag = helper.replace("CutTool", "OriginDrag");
        assert_eq!(lines(&format!("struct OriginDrag {{\n    snap: DrawSnap,\n}}\n{drag}{}", tool("self.press(cx, p)", ""))), [0; 0]);
    }

    #[test]
    fn other_hovers_and_other_code_are_not_reported() {
        for body in ["self.join.hover(p)", "self.hover(cx, p)", "self.snap.press(cx, p, &[], None)", "self.snap.hover_object(cx, p)"] {
            assert_eq!(lines(&tool(body, "")), [0; 0], "{body}");
        }
        let src = tool("self.snap.hover(cx, p, &[], None)", "");
        assert_eq!(hits_in("crates/engine/src/cut.rs", &src), []);
        assert_eq!(lines(&format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), [0; 0]);
        assert_eq!(lines(&src.replace("impl Tool for", "impl Drop for")), [0; 0]);
        // Comments that name the method do not define it.
        assert_eq!(lines(&src.replace("    fn pointer", "    // fn hover_object is missing\n    fn pointer")), [9]);
    }

    #[test]
    fn the_hit_says_what_to_write_and_takes_a_reason() {
        let src = tool("self.snap.hover(cx, p, &[], None)", "");
        let failed = finish(&hits_in(TOOL, &src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("unnamed-snap") && failed.contains("`CutTool` snaps here"), "{failed}");
        let allowed = src.replace("        self.snap", "        // test-lint: allow unnamed-snap the canvas shows its own mark\n        self.snap");
        assert_ne!(allowed, src);
        assert_eq!(lines(&allowed), [0; 0]);
    }
}
