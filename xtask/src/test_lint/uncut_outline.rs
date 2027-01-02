//! The `uncut-outline` rule: a tool or a command that takes the whole outline of a path that a
//! clipping mask can cut.
//!
//! `node_outline` gives the outline of a path as if nothing clips it. A tool that builds faces from the
//! paths of a selection with it lets a click land on a part that the clip group hides. In
//! `crates/tools/src/builder`, `shape_builder_shapes` cuts a path to every mask around it, and
//! `shown_paths` cuts the paths inside the object it gets to the masks inside that object.
//! `clip_area` gives the outline that one clip group clips to. It leaves the group's members uncut.
//!
//! The rule reads the code of `crates/tools/src` and `crates/engine/src/cmd` that ships, and reports each
//! use of the `node_outline` of the builder. It exempts uses whose owning function names one of those
//! three helpers or `is_masked` in its own body, excluding imports and nested function bodies. The
//! rule does not follow an import under another name or check which object a helper gets. A function
//! that reads the path of a node without `node_outline` is not found.

use super::flow::{Span, callables};
use super::loops::shipped;
use super::{File, Hit, Rule, contains, imports, statement_end, words};

/// The folders of the tools and the commands.
const READ: [&str; 2] = ["crates/tools/src/", "crates/engine/src/cmd/"];

/// The file of the helpers that cut a path to its masks.
const HELPERS: &str = "crates/tools/src/builder/clipped.rs";

/// What a function that reads the masks around a path calls.
const CUTS: [&str; 4] = ["shown_paths", "shape_builder_shapes", "clip_area", "is_masked"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if file.path == HELPERS || !READ.iter().any(|dir| file.path.starts_with(dir)) || !contains(&file.m, b"node_outline") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    // A named closure has a scope, and it belongs to the function around it.
    let functions: Vec<Span> = callables(m).into_iter().filter(|c| c.scope.is_none()).map(|c| c.body).collect();
    let owner = |at| functions.iter().copied().filter(|&(from, to)| from < at && at < to).max();
    let imports: Vec<Span> = imports(m).into_iter().map(|at| (at, statement_end(m, at))).collect();
    let in_import = |at| imports.iter().any(|&(from, to)| from < at && at < to);
    let reads_masks = |(from, to): Span| {
        CUTS.iter().any(|name| words(m, name.as_bytes(), from, to).into_iter().any(|at| !in_import(at) && owner(at) == Some((from, to))))
    };
    let mut hits = vec![];
    for at in words(m, b"node_outline", 0, m.len()) {
        if in_import(at) || owner(at).is_none_or(reads_masks) {
            continue;
        }
        hits.push(file.hit(at, Rule::UncutOutline, "", "the outline is read as if no clipping mask cuts the path".to_owned()));
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/tools/src/fill.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "uncut-outline").collect()
    }

    const PLAIN: &str = "use super::builder::node_outline;\n\nfn faces(leaves: &[&Node]) -> Vec<Shape> {\n    let found = leaves.iter().filter_map(|l| node_outline(l));\n    found.map(Shape::of).collect()\n}\n";

    #[test]
    fn a_whole_outline_in_a_tool_or_a_command_is_reported() {
        for path in [FILE, "crates/tools/src/builder/map.rs", "crates/engine/src/cmd/fill.rs"] {
            assert_eq!(hits_in(path, PLAIN).iter().map(|h| h.line).collect::<Vec<_>>(), [4], "{path}");
        }
        // A bound that names what the type captures, after the other one and before it.
        for bounds in ["impl Iterator<Item = Shape> + use<>", "impl use<> + Iterator<Item = Shape>"] {
            let src = PLAIN.replace("Vec<Shape> {", &format!("{bounds} {{"));
            assert_ne!(src, PLAIN);
            let next = "fn more(leaf: &Node) -> Option<PathData> {\n    node_outline(leaf)\n}\n";
            let lines: Vec<usize> = hits_in(FILE, &format!("{src}{next}")).iter().map(|h| h.line).collect();
            assert_eq!(lines, [4, 8], "{bounds}");
        }
        // Passed on as a value, and through the module of the builder.
        for outline in ["leaves.iter().copied().filter_map(node_outline)", "leaves.iter().filter_map(|l| b::node_outline(l))"] {
            let src = PLAIN.replace("leaves.iter().filter_map(|l| node_outline(l))", outline);
            assert_ne!(src, PLAIN);
            assert_eq!(hits_in(FILE, &src).len(), 1, "{outline}");
        }
    }

    #[test]
    fn a_function_that_reads_the_masks_is_not_reported() {
        for masks in [
            "let mut shown = vec![]; shown_paths(root, &mut shown);",
            "let (shapes, inputs) = b::shape_builder_shapes(doc, roots, false);",
            "let area = clip_area(root);",
            "let whole = !is_masked(doc, line);",
        ] {
            let src = PLAIN.replace("    found.map", &format!("    {masks}\n    found.map"));
            assert_ne!(src, PLAIN);
            assert_eq!(hits_in(FILE, &src), [], "{masks}");
        }
        // Another function of the file reads them.
        assert_eq!(hits_in(FILE, &format!("{PLAIN}fn other() {{\n    clip_area(root);\n}}\n")).len(), 1);
        assert_eq!(hits_in(FILE, &format!("fn other() {{\n    clip_area(root);\n{PLAIN}}}\n")).len(), 1);
        let src = PLAIN.replace("    let found", "    fn other(root: &Node) { clip_area(root); }\n    let found");
        assert_eq!(hits_in(FILE, &src).len(), 1);
    }

    #[test]
    fn importing_a_mask_helper_does_not_exempt_the_function() {
        let src = PLAIN.replace("    let found", "    use super::builder::{clip_area as area, shown_paths};\n    let found");
        assert_eq!(hits_in(FILE, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
    }

    #[test]
    fn other_code_is_not_read() {
        for path in [super::HELPERS, "crates/tools/src/builder/tests.rs", "crates/engine/src/session.rs", "crates/ui-egui/src/canvas/outline.rs"] {
            assert_eq!(hits_in(path, PLAIN), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), []);
        // The definition, an import in a function and a re-export.
        let src = "pub use lookup::{faces, node_outline};\npub fn node_outline(n: &Node) -> Option<PathData> {\n    n.path()\n}\nfn f() {\n    use super::node_outline;\n}\n";
        assert_eq!(hits_in(FILE, src), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("uncut-outline") && failed.contains("shown_paths"), "{failed}");
        let allowed = PLAIN.replace("    let found", "    // test-lint: allow uncut-outline the art is in no clip group\n    let found");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
