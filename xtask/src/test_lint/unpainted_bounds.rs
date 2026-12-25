//! The `unpainted-bounds` rule: a list of the bounds of every path in some art, with the paths that
//! draw nothing.
//!
//! `art.walk(|n| if matches!(n.kind, NodeKind::Path { .. }) { boxes.extend(n.geometric_bounds()) })`
//! takes a path without a fill and a stroke like any other. The test passes when the code under test
//! loses the paint of the shape, and it fails when an unpainted path is added that changes nothing on
//! the page. Take the paths that draw, or assert that each path draws:
//! `n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()`. The appearance of a compound path
//! paints its members, whose own appearance can be empty: take the `NodeKind::Compound` there.
//!
//! The rule reads the closure of a `walk(…)`, or of a function whose name starts with `walk_`, in test
//! code. It reports one that keeps the bounds of the paths with `push`, `extend` or `union` and reads
//! nothing else of an object than its kind and its bounds.
//!
//! These are not reported:
//!
//! - A closure that reads the appearance, the id, the name or anything else of the object, or passes the
//!   object or its path to a function.
//! - One that takes other objects too, or that takes some of the paths by a field of `NodeKind::Path`,
//!   such as `clipping: true`. `clipping: false` does not count: a path that does not clip can still
//!   have no paint.
//! - One that only counts the paths of a size, and one that takes the bounds of every object.
//! - One with a `match`, an `else`, a `return` or a `!`: the bounds it keeps can be those of the other
//!   objects. The same holds for bounds that are kept outside the `if` that asks for a path.
//! - One that reads a field of the path, such as `path.subpaths`.
//! - A closure that a local holds, and a loop over a list of objects.

use super::flow::{Span, arguments, unborrowed};
use super::{File, Hit, Rule, calls_at, closure_params_end, in_regions, is_ident, matching, norm, skip_ws, split_args, words};

/// What the closure can read of the object.
const READS: &[&str] = &["kind", "path_data()", "geometric_bounds()", "visual_bounds()"];

/// Methods that give the bounds of an object or of a path.
const BOUNDS: &[&str] = &["geometric_bounds", "visual_bounds", "bounds", "control_bounds"];

/// Methods that keep the bounds.
const KEEPS: &[&str] = &["push", "extend", "union"];

/// Other calls that the closure can have: they read a rectangle or lead to one.
const PLAIN: &[&str] = &[
    "path_data",
    "matches!",
    "unwrap",
    "unwrap_or_default",
    "expect",
    "map",
    "map_or",
    "and_then",
    "then",
    "flatten",
    "into_iter",
    "is_some",
    "width",
    "height",
    "size",
    "origin",
    "center",
    "round",
];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let walks = |name: &str| name == "walk" || name.starts_with("walk_");
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(at, name, _)| walks(name) && in_regions(&file.regions, *at));
    let found = calls.filter_map(|(at, ..)| {
        let closure = unborrowed(m, *arguments(m, at).last()?);
        takes_every_path(m, closure).then(|| {
            let mut hit = file.hit(at, Rule::UnpaintedBounds, file.test_at(at), "takes the bounds of paths that draw nothing too".to_owned());
            hit.last = file.lines.of(closure.1 - 1);
            hit
        })
    });
    found.collect()
}

/// Whether `closure` keeps the bounds of each path it gets and looks at nothing else.
fn takes_every_path(m: &[u8], (from, to): Span) -> bool {
    if m.get(from) != Some(&b'|') {
        return false;
    }
    let Some(params) = closure_params_end(m, from, to) else { return false };
    let pattern = norm(&m[from + 1..params]);
    let node = pattern.split(':').next().unwrap_or_default();
    let body = (params + 1, to);
    let calls = calls_at(m, body.0, body.1);
    let has = |names: &[&str]| calls.iter().any(|(_, name, _)| names.contains(&name.as_str()));
    !node.is_empty()
        && node.bytes().all(is_ident)
        && has(BOUNDS)
        && has(KEEPS)
        && calls.iter().all(|(_, name, _)| [BOUNDS, KEEPS, PLAIN, &["Some"]].iter().any(|names| names.contains(&name.as_str())))
        && words(m, node.as_bytes(), body.0, body.1).into_iter().all(|at| reads_kind_or_bounds(m, at, node.len()))
        && [&b"match"[..], b"else", b"return"].iter().all(|word| words(m, word, body.0, body.1).is_empty())
        && plain_fields(m, body)
        && negates_nothing(m, body)
        && only_paths(m, body)
        && calls.iter().filter(|(_, name, _)| KEEPS.contains(&name.as_str())).all(|(at, ..)| after_path_test(m, body, *at))
}

/// Whether the only `!` in the closure body is the one of `matches!`. A `!=` counts as another one.
fn negates_nothing(m: &[u8], (from, to): Span) -> bool {
    (from..to).filter(|&i| m[i] == b'!').all(|i| m[from..i].trim_ascii_end().ends_with(b"matches"))
}

/// Whether the fields that the closure body reads are only the kind of the object and the sides of a
/// rectangle.
fn plain_fields(m: &[u8], (from, to): Span) -> bool {
    (from..to).filter(|&i| m[i] == b'.' && m[i - 1] != b'.').all(|dot| {
        let at = skip_ws(m, dot + 1);
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        let field = m[at..end].first().is_some_and(|c| !c.is_ascii_digit()) && m.get(skip_ws(m, end)) != Some(&b'(');
        !field || matches!(&m[at..end], b"kind" | b"x0" | b"y0" | b"x1" | b"y1")
    })
}

/// Whether the call at `keep` runs only for a path: a path is in its arguments, or it is in the block of
/// an `if` that asks for a path.
fn after_path_test(m: &[u8], (from, to): Span, keep: usize) -> bool {
    let within = |open: usize, at: usize| matching(m, open).is_some_and(|close| open < at && at < close);
    let tests = [&b"path_data"[..], b"NodeKind"].into_iter().flat_map(|word| words(m, word, from, to));
    tests.into_iter().any(|test| {
        if (keep..test).find(|&i| m[i] == b'(').is_some_and(|open| within(open, test)) {
            return true;
        }
        // Past the braces of `NodeKind::Path { .. }`, which open no block.
        let after = if m[test..].starts_with(b"NodeKind") {
            (test..to).find(|&i| m[i] == b'{').and_then(|open| matching(m, open)).map_or(to, |close| close + 1)
        } else {
            test
        };
        (after..to).find(|&i| matches!(m[i], b'{' | b';')).is_some_and(|open| m[open] == b'{' && within(open, keep))
    })
}

/// Whether the object whose name of `len` letters is at `at` is read there for its kind or its bounds.
fn reads_kind_or_bounds(m: &[u8], at: usize, len: usize) -> bool {
    let dot = skip_ws(m, at + len);
    if m.get(dot) != Some(&b'.') {
        return false;
    }
    let from = skip_ws(m, dot + 1);
    let name = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_ws(m, name);
    let end = if m.get(open) == Some(&b'(') { matching(m, open).map_or(name, |close| close + 1) } else { name };
    READS.contains(&norm(&m[from..end]).as_str())
}

/// Whether the closure body takes the paths, whatever is in them, and no other objects.
fn only_paths(m: &[u8], (from, to): Span) -> bool {
    let kinds = words(m, b"NodeKind", from, to);
    if kinds.is_empty() {
        return !words(m, b"path_data", from, to).is_empty();
    }
    let plain = |at: usize| {
        let colons = skip_ws(m, at + b"NodeKind".len());
        let kind = skip_ws(m, colons + b"::".len());
        let end = kind + m[kind..to].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_ws(m, end);
        let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { return false };
        let fields = split_args(m, open + 1, close).into_iter().map(|(from, to)| norm(&m[from..to]));
        let plain = |field: String| match &m[kind..end] {
            b"Path" => field == "path" || field.starts_with("path:") || matches!(field.as_str(), "" | ".." | "clipping:false" | "guide:false"),
            b"Compound" => matches!(field.as_str(), "" | ".."),
            _ => false,
        };
        fields.into_iter().all(plain)
    };
    kinds.into_iter().all(plain)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unpainted-bounds").collect()
    }

    fn in_test(body: &str) -> usize {
        hits("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\nlet mut out = vec![];\n{body}\nassert_eq!(out, [square]);\n}}\n")).len()
    }

    #[test]
    fn a_list_of_the_bounds_of_every_path_is_reported() {
        for body in [
            "art.walk(&mut |n| {\n    if matches!(n.kind, NodeKind::Path { .. }) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if let NodeKind::Path { path, .. } = &n.kind {\n        out.extend(path.bounds());\n    }\n});",
            "doc.walk(|n| {\n    if let NodeKind::Path { path: p, .. } = &n.kind {\n        out.extend(p.control_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if n.path_data().is_some() {\n        out.extend(n.visual_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if let Some(b) = n.path_data().and_then(|p| p.bounds()) {\n        out.push((b.x0.round() as i64, b.y0.round() as i64));\n    }\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { clipping: false, .. }) {\n        let b = n.geometric_bounds().unwrap();\n        out.push((b.width().round(), b.height().round()));\n    }\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })\n        && let Some(r) = n.geometric_bounds()\n    {\n        ink = Some(ink.map_or(r, |b| b.union(r)));\n    }\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, vectorcraft_doc::NodeKind /* any */ :: Path { .. }) {\n        out.push(n /* the path */ .geometric_bounds().unwrap());\n    }\n});",
            "n.walk(&mut |n: &Node| out.extend(n.path_data().and_then(|p| p.bounds()).map(|b| b.x0)));",
            "tile.walk(&mut |n| out.extend(n.path_data().is_some().then(|| n.geometric_bounds()).flatten()));",
            "walk_with_masks(&art, &mut |n| out.extend(n.path_data().and_then(|p| p.bounds())));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn paths_that_draw_are_not_reported() {
        for paints in [
            "(n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke())",
            "n.appearance.items.iter().any(crate::paints)",
            "draws(n)",
            "n.id == NodeId(4)",
            "n.name.as_deref() == Some(\"Cut\")",
        ] {
            let body =
                format!("art.walk(|n| {{\nif matches!(n.kind, NodeKind::Path {{ .. }}) && {paints} {{\nout.extend(n.geometric_bounds());\n}}\n}});");
            assert_eq!(in_test(&body), 0, "{paints}");
        }
        let asserted =
            "art.walk(|n| {\nif n.path_data().is_some() {\nassert!(n.appearance.has_drawn_stroke());\nout.extend(n.geometric_bounds());\n}\n});";
        assert_eq!(in_test(asserted), 0);
        let control = "art.walk(|n| {\nif matches!(n.kind, NodeKind::Path { .. }) {\nout.extend(n.geometric_bounds());\n}\n});";
        assert_eq!(in_test(control), 1);
    }

    #[test]
    fn other_closures_are_not_reported() {
        for body in [
            // Other objects, or all of them.
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Image(_)) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Image(_)) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if !matches!(n.kind, NodeKind::Path { .. }) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if !n.is_layer() {\n        out.push(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| match &n.kind {\n    NodeKind::Path { .. } => {}\n    _ => out.extend(n.geometric_bounds()),\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { .. }) {\n        paths += 1;\n    } else {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if n.path_data().is_some() {\n        return;\n    }\n    out.extend(n.geometric_bounds());\n});",
            "doc.walk(|n| {\n    if !n.path_data().is_some() {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if n.path_data().is_some() {\n        paths += 1;\n    }\n    out.extend(n.geometric_bounds());\n});",
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { .. }) {\n        paths += 1;\n    }\n    if all {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if n.is_layer() || n.path_data().is_some() {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if !(all || matches!(n.kind, NodeKind::Path { .. })) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    let path = n.path_data().is_some();\n    if !path {\n        out.extend(n.geometric_bounds());\n    }\n});",
            // Paths that have no paint by what they are.
            "doc.walk(|n| {\n    if matches!(n.kind, NodeKind::Path { clipping: true, .. }) {\n        out.extend(n.geometric_bounds());\n    }\n});",
            "doc.walk(|n| {\n    if let NodeKind::Group { children, clip: true } = &n.kind {\n        out.extend(children[0].path_data().and_then(|p| p.bounds()));\n    }\n});",
            // More of the path than its bounds.
            "doc.walk(|n| {\n    if let NodeKind::Path { path, .. } = &n.kind\n        && path.subpaths[0].closed\n    {\n        out.extend(path.bounds());\n    }\n});",
            "doc.walk(|n| {\n    if let NodeKind::Path { path, rule, .. } = &n.kind {\n        out.push((path.bounds(), *rule));\n    }\n});",
            "doc.walk(|n| {\n    if let Some(p) = n.path_data() {\n        out.push(p.bounds());\n        drawn = drawn.plus(Budget::of(p));\n    }\n});",
            "doc.walk(|n| {\n    if let Some(p) = n.path_data() {\n        out.push((p.bounds(), p.subpaths.iter().map(|s| s.area()).sum::<f64>()));\n    }\n});",
            // A count, and no bounds.
            "doc.walk(|n| found += usize::from(n.path_data().and_then(|p| p.bounds()).is_some_and(|b| b.width() == 5.0)));",
            "doc.walk(|n| out.extend(n.path_data().cloned()));",
            "doc.walk(collect);",
            "doc.walk(&mut || out.push(square));",
            "for n in leaves(&art) {\n    out.extend(n.path_data().and_then(|p| p.bounds()));\n}",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn helpers_count_only_in_test_code() {
        let helper = "fn boxes(n: &Node) -> Vec<Rect> {\nlet mut out = vec![];\nn.walk(&mut |c| {\nif let NodeKind::Path { path, .. } = &c.kind {\nout.extend(path.bounds());\n}\n});\nout\n}\n";
        let found = hits("crates/x/src/tests.rs", helper);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.last, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(3, 7, "", "takes the bounds of paths that draw nothing too")]);
        assert!(hits("crates/x/src/lib.rs", helper).is_empty(), "code that ships");
        assert_eq!(hits("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod tests {{\n{helper}}}\n")).len(), 1);
    }

    #[test]
    fn the_hit_is_the_closure_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet mut out = vec![];\nart.walk(|n| {\nif n.path_data().is_some() {\nout.extend(n.geometric_bounds());\n}\n});\nassert_eq!(out, [square]);\n}\n";
        let found = hits("crates/x/src/tests.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.last, h.test.as_str())).collect::<Vec<_>>(), [(4, 8, "t")]);
        assert!(touches(&found[0], Some(&[5].into())), "the check of the paint went from the closure");
        assert!(!touches(&found[0], Some(&[9].into())), "another line of the test");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unpainted-bounds") && failed.contains("has_drawn_fill()"), "{failed}");
        let allowed = src.replace("art.walk", "// test-lint: allow unpainted-bounds the test draws a clipping path\nart.walk");
        assert_ne!(src, allowed);
        assert!(hits("crates/x/src/tests.rs", &allowed).is_empty());
    }
}
