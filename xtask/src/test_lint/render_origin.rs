//! The `render-origin` rule: a part of a view drawn from an origin of its own, compared pixel by
//! pixel with the whole view.
//!
//! A renderer that draws a part of a view takes the part's corner as its origin. The rasterizer's
//! coordinates then round differently, so a pixel on an edge or in a gradient can be one level
//! away from the same pixel of the whole view, on some processors only. The two are equal exactly
//! where the art is flat.
//!
//! The rule reads the functions of the test code. The part is a local that holds
//! `renderer.render(document, width, height, translate, options)`, where the view `translate` is
//! `Affine::translate(…) * view`, or `Affine::translate(…)` alone, and the whole is one drawn with
//! `view` itself, or with `Affine::IDENTITY`. A `&Rendered` parameter counts as a whole too when a
//! function of the file passes such a local for it. The rule reports an assertion that they are equal:
//!
//! - after `copy_from_slice` puts pixels of the part in the buffer that the assertion compares with
//!   the pixels of the whole;
//! - on their pixels in a loop over a range of coordinates.
//!
//! A comparison with a tolerance, one of two renders of the same view, one of pixels that the test
//! names one by one, one of a `let mut`, which the test changes after it is drawn, and a view that
//! the rule cannot follow are not reported.

use super::document_date::{Code, Source, Span};
use super::{File, Hit, Rule, contains, find_all, in_regions, is_ident, matching, norm, skip_ws, split_args, words};

/// A local or a parameter that holds a drawn view.
struct Drawn {
    name: String,
    /// The `let` and the end of its value, or `None` for a parameter.
    at: Option<Span>,
    /// The functions that pass a drawn view for a parameter.
    callers: Vec<Span>,
    /// What the view is, which a parameter does not tell, and what it is without the translation in
    /// front.
    view: Option<String>,
    from: Option<String>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !contains(&file.m, b"Affine::translate") || !contains(&file.m, b".render(") {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let mut hits: Vec<Hit> = vec![];
    let functions = source.functions.iter().flat_map(|(name, codes)| codes.iter().map(move |&(code, _)| (name, code)));
    for (function, code) in functions.filter(|(_, code)| in_regions(&file.regions, code.body.0)) {
        let mut drawn = drawn(&source, code);
        if drawn.iter().any(|part| part.from.is_some()) {
            drawn.extend(given(&source, function, code));
        }
        for part in &drawn {
            let Some(base) = &part.from else { continue };
            for whole in drawn.iter().filter(|whole| whole.view.as_ref().is_none_or(|view| view == base)) {
                let Some(at) = compared(&source, code, part, whole) else { continue };
                let note = format!("compares `{}`, drawn from an origin of its own, exactly with `{}`", part.name, whole.name);
                let mut hit = file.hit(at, Rule::RenderOrigin, file.test_at(at), note);
                for &(from, to) in whole.callers.iter().chain([&(code.params.0, code.body.1)]) {
                    hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
                }
                if !hits.iter().any(|other| other.line == hit.line) {
                    hits.push(hit);
                }
            }
        }
    }
    hits
}

/// The `&Rendered` parameters of the function `name` that a function of the file gives a local with
/// a view drawn without a translation.
fn given(source: &Source, name: &str, code: Code) -> Vec<Drawn> {
    let m = source.m;
    let passes = |caller: Code, index: usize| {
        words(m, name.as_bytes(), caller.body.0, caller.body.1).into_iter().any(|at| {
            let (open, front) = (skip_ws(m, at + name.len()), m[..at].trim_ascii_end());
            // `other::check(…)`, `object.check(…)` and a local with the name call something else.
            let other = [&b"fn"[..], b"::", b"."].iter().any(|end| front.ends_with(end))
                || source.local(caller, name, at).is_some()
                || source.bound(caller, name, at)
                || source.only(name, at).is_none();
            let call = matching(m, open).filter(|_| m[open] == b'(' && !other);
            let Some((from, to)) = call.and_then(|close| split_args(m, open + 1, close).get(index).copied()) else { return false };
            let passed = norm(&m[from..to]);
            let Some(local) = passed.strip_prefix('&').and_then(|local| source.local(caller, local, at)) else { return false };
            drawn(source, caller).iter().any(|whole| whole.at.is_some_and(|(bound, _)| bound == local) && whole.from.is_none())
        })
    };
    let params = split_args(m, code.params.0, code.params.1).into_iter().enumerate().filter_map(|(index, (from, to))| {
        let param = norm(&m[from..to]);
        let (name, kind) = param.split_once(':')?;
        let kind = kind.strip_prefix('&')?;
        if kind != "Rendered" && !kind.ends_with("::Rendered") {
            return None;
        }
        let callers = source.functions.values().flatten().map(|&(caller, _)| caller).filter(|&caller| passes(caller, index));
        let callers: Vec<Span> = callers.map(|caller| (caller.params.0, caller.body.1)).collect();
        (!callers.is_empty()).then(|| Drawn { name: name.to_owned(), at: None, callers, view: None, from: None })
    });
    params.collect()
}

/// The locals of `code` that hold a drawn view, outside its closures.
fn drawn(source: &Source, code: Code) -> Vec<Drawn> {
    let m = source.m;
    let mut out = vec![];
    for at in words(m, b"let", code.body.0, code.body.1) {
        let start = skip_ws(m, at + "let".len());
        let name = String::from_utf8_lossy(&m[start..start + m[start..].iter().take_while(|&&c| is_ident(c)).count()]).into_owned();
        let Some(((from, to), None)) = source.value(at, &name) else { continue };
        let Some(open) = find_all(&m[from..to], b".render(").last().map(|p| from + p + ".render".len()) else { continue };
        if matching(m, open).is_none_or(|close| close + 1 != to) || source.in_closure(code, at) || source.assigned(code, &name) {
            continue;
        }
        let args = split_args(m, open + 1, to - 1);
        let Some(&view) = args.get(3) else { continue };
        let Some((view, from)) = view_of(source, code, view, at) else { continue };
        out.push(Drawn { name, at: Some((at, to)), callers: vec![], view: Some(view), from });
    }
    out
}

/// The view that `span` is, read at `at`, and the one that `Affine::translate(…)` in front of it
/// moves. `None` when an assignment can change it between two renders.
fn view_of(source: &Source, code: Code, span: Span, at: usize) -> Option<(String, Option<String>)> {
    let m = source.m;
    let resolved = |span: Span| -> Option<Span> {
        let (from, to) = source.bare(span);
        let name = norm(&m[from..to]);
        if name.is_empty() || !name.bytes().all(is_ident) {
            return Some((from, to));
        }
        if source.assigned(code, &name) {
            return None;
        }
        let value = source.local(code, &name, at).and_then(|bound| source.value(bound, &name));
        Some(value.and_then(|(value, index)| index.is_none().then_some(value)).unwrap_or((from, to)))
    };
    let (from, to) = resolved(span)?;
    let view = norm(&m[from..to]);
    if !view.starts_with("Affine::translate(") {
        return Some((view, None));
    }
    let open = from + m[from..to].iter().position(|&c| c == b'(')?;
    let close = matching(m, open)?;
    let offset = norm(&m[open + 1..close]);
    if offset == "Vec2::ZERO" || offset.trim_matches(['(', ')']).split(',').all(|n| n.parse().is_ok_and(|n: f64| n == 0.0)) {
        return Some((view, None));
    }
    let rest = skip_ws(m, close + 1);
    let base = if rest >= to {
        Some("Affine::IDENTITY".to_owned())
    } else if m[rest] == b'*' {
        let (from, to) = resolved((rest + 1, to))?;
        Some(norm(&m[from..to]))
    } else {
        None
    };
    Some((view, base))
}

/// Where `code` asserts that pixels of `part` are exactly those of `whole`.
fn compared(source: &Source, code: Code, part: &Drawn, whole: &Drawn) -> Option<usize> {
    let m = source.m;
    let drawn_by = |drawn: &Drawn| drawn.at.map_or(code.body.0, |(_, end)| end);
    let after = drawn_by(part).max(drawn_by(whole));
    // The buffer of the pixels in `span`, without the slice of it.
    let buffer = |span: Span| {
        let (from, to) = source.bare(span);
        let text = norm(&m[from..to]);
        text.strip_suffix(".pixels").map_or(text.clone(), str::to_owned)
    };
    // Whether the name still means this render at `at`, not a later local with that name.
    let means = |drawn: &Drawn, at: usize| match drawn.at {
        Some((bound, _)) => source.local(code, &drawn.name, at) == Some(bound),
        None => source.parameter(code, &drawn.name, at).is_some(),
    };
    let pixels = format!("{}.pixels", part.name);
    let patched: Vec<(usize, String)> = words(m, b"copy_from_slice", drawn_by(part), code.body.1)
        .into_iter()
        .filter_map(|at| {
            let open = skip_ws(m, at + "copy_from_slice".len());
            let given = norm(&m[open + 1..matching(m, open)?]);
            // The copied pixels: `&part.pixels[from..to]`.
            let given = given.trim_start_matches('&').strip_prefix(&pixels)?;
            if !given.starts_with('[') || !means(part, at) {
                return None;
            }
            let start = m[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
            let target = norm(&m[start..at]);
            let target = &target[..target.bytes().take_while(|&c| is_ident(c) || c == b'.').count()];
            Some((at, target.strip_suffix(".pixels").unwrap_or(target).to_owned()))
        })
        .collect();
    source.compared(code, "==").into_iter().filter(|&(at, ..)| at > after && means(whole, at)).find_map(|(at, a, b)| {
        let sides = [(a, b), (b, a)];
        let whole_buffer = |(_, other): &(Span, Span)| buffer(*other) == whole.name;
        let patch = sides.iter().any(|side| {
            whole_buffer(side)
                && patched.iter().any(|(copied, target)| {
                    let same = source.local(code, target, *copied) == source.local(code, target, at);
                    *copied < at && same && *target == buffer(side.0) && *target != whole.name
                })
        });
        let looped = sides.iter().any(|&(one, other)| {
            let (one, other) = (source.bare(one), source.bare(other));
            means(part, at) && one_pixel(m, one, &part.name) && one_pixel(m, other, &whole.name) && each_of_a_range(source, code, at, one)
        });
        (patch || looped).then_some(at)
    })
}

/// Whether `span` reads one pixel of the view `name`: `view.pixel(x, y)`.
fn one_pixel(m: &[u8], (from, to): Span, name: &str) -> bool {
    let Some(open) = m[from..to].iter().position(|&c| c == b'(').map(|p| from + p) else { return false };
    norm(&m[from..open]) == format!("{name}.pixel") && matching(m, open).is_some_and(|close| close + 1 == to)
}

/// Whether `span`, read at `at`, uses the name of a `for` loop around `at` that counts through a
/// range.
fn each_of_a_range(source: &Source, code: Code, at: usize, (from, to): Span) -> bool {
    let m = source.m;
    words(m, b"for", code.body.0, at).into_iter().any(|start| {
        let Some(open) = (start..at).find(|&p| m[p] == b'{') else { return false };
        if matching(m, open).is_none_or(|close| close < at) {
            return false;
        }
        let head = &m[start + "for".len()..open];
        let Some(&split) = words(head, b"in", 0, head.len()).first() else { return false };
        let name = head[..split].trim_ascii();
        !name.is_empty()
            && name.iter().all(|&c| is_ident(c))
            && contains(&head[split..], b"..")
            && !head[split..].contains(&b'[')
            && !words(m, name, from, to).is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "render-origin").map(|h| (h.line, h.note)).collect()
    }

    /// How many hits a test with `body` has, after it draws a view and a part of it.
    fn in_test(body: &str) -> usize {
        found(&format!("#[test]\nfn t() {{\n{DRAWN}{body}\n}}\n")).len()
    }

    const DRAWN: &str = "let whole = r.render(&d, W, H, view, &opts);\n\
         let part = r.render(&d, w, h, Affine::translate((-f64::from(x0), -f64::from(y0))) * view, &opts);\n";
    const COPY: &str =
        "let mut patched = before.pixels.clone();\nfor y in 0..h {\npatched[to..to + n].copy_from_slice(&part.pixels[from..from + n]);\n}\n";
    const EACH: &str = "for y in 0..h {\nfor x in 0..w {\nassert_eq!(part.pixel(x, y), whole.pixel(x0 + x, y0 + y), \"at {x}, {y}\");\n}\n}";

    #[test]
    fn a_part_from_its_own_origin_compared_exactly_is_found() {
        let src = format!("#[test]\nfn t() {{\n{DRAWN}{EACH}\n}}\n");
        assert_eq!(found(&src), [(7, "compares `part`, drawn from an origin of its own, exactly with `whole`".to_owned())]);
        for body in [
            format!("{COPY}assert!(patched == whole.pixels, \"drawn again\");"),
            format!("{COPY}assert_eq!(whole.pixels, patched);"),
            "for i in 0..n {\nassert!(whole.pixel(x0 + i, y0) == part.pixel(i, 0));\n}".to_owned(),
        ] {
            assert_eq!(in_test(&body), 1, "{body}");
        }
        let named = "let corner = Affine::translate((-9.0, -4.0));\nlet whole = r.render(&d, W, H, Affine::IDENTITY, &opts);\n\
             let part = r.render(&d, w, h, corner, &opts);\n";
        assert_eq!(found(&format!("#[test]\nfn t() {{\n{named}{EACH}\n}}\n")).len(), 1, "a named view with no other one in it");
        let first = format!(
            "let part = r.render(&d, w, h, Affine::translate((-9.0, -4.0)) * view, &opts);\n{COPY}\
             let whole = r.render(&d, W, H, view, &opts);\nassert!(patched == whole.pixels);"
        );
        assert_eq!(found(&format!("#[test]\nfn t() {{\n{first}\n}}\n")).len(), 1, "a part that is copied before the whole view is drawn");
        let helper = format!("fn check(r: &mut Renderer) {{\n{DRAWN}{EACH}\n}}\n#[test]\nfn t() {{\ncheck(&mut r);\n}}\n");
        assert_eq!(found(&helper).len(), 1, "a function that a test calls");
        for body in [EACH.to_owned(), format!("{COPY}assert!(patched == whole.pixels);"), format!("{EACH}\nif stop {{\nreturn;\n}}\nfinish();")] {
            assert_eq!(found(&given("whole: &Rendered", &body, "view")).len(), 1, "a whole view that the function is given: {body}");
        }
    }

    /// A function that draws a part of a view and compares it with its parameter, and a test that
    /// passes it what `view` draws.
    fn given(param: &str, body: &str, view: &str) -> String {
        let (_, part) = DRAWN.split_once('\n').unwrap();
        let test = format!("#[test]\nfn t() {{\nlet all = r.render(&d, W, H, {view}, &opts);\ncheck(&mut r, &all);\n}}\n");
        format!("fn check(r: &mut Renderer, {param}) {{\n{part}{body}\n}}\n{test}")
    }

    /// Renders of one view, a tolerance, flat places, and views the rule cannot follow.
    #[test]
    fn renders_of_one_origin_and_tolerant_comparisons_pass() {
        let one_view = |first: &str, second: &str| {
            let drawn = format!("let whole = r.render(&d, W, H, {first}, &opts);\nlet part = r.render(&d, w, h, {second}, &opts);\n");
            found(&format!("#[test]\nfn t() {{\n{drawn}{EACH}\n}}\n")).len()
        };
        let moved = "Affine::translate((3.0, 0.0)) * view";
        for (first, second) in
            [(moved, moved), ("view", "view"), ("view", "moved(view)"), ("other", moved), ("view", "Affine::translate((0.0, -0.)) * view")]
        {
            assert_eq!(one_view(first, second), 0, "{first}, {second}");
        }
        let again = format!("let part = r.render(&d, W, H, view, &opts);\n{EACH}");
        assert_eq!(in_test(&again), 0, "a later render with the name of the part");
        let scratch = format!("{{\n{COPY}}}\nlet patched = redrawn(&d);\nassert!(patched == whole.pixels);");
        assert_eq!(in_test(&scratch), 0, "another buffer with the name of the one copied to");
        for body in [
            "for y in 0..h {\nassert!(near(part.pixel(0, y), whole.pixel(x0, y0 + y), 1));\n}",
            "for y in [32, 500] {\nassert_eq!(part.pixel(8, y), whole.pixel(x0 + 8, y0 + y));\n}",
            "assert_eq!(part.pixel(8, 8), whole.pixel(x0 + 8, y0 + 8));",
            "for x in 0..w {\nassert_eq!(part.pixel(x, 0), [255; 4]);\n}",
            "for x in 0..w {\nassert_eq!(part.pixel(x, 0)[3], whole.pixel(x0 + x, y0)[3]);\n}",
            "assert_ne!(part.pixels, whole.pixels);",
            "let mut patched = before.pixels.clone();\npatched[to..to + n].copy_from_slice(&other.pixels[from..from + n]);\n\
             assert!(patched == whole.pixels);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let assigned = DRAWN.replace("let part", "let mut part") + "part = r.render(&d, W, H, view, &opts);\n";
        assert_eq!(found(&format!("#[test]\nfn t() {{\n{assigned}{EACH}\n}}\n")).len(), 0, "a part that is drawn again");
        let evened = DRAWN.replace("let ", "let mut ") + "quantize(&mut whole);\nquantize(&mut part);\n";
        assert_eq!(found(&format!("#[test]\nfn t() {{\n{evened}{EACH}\n}}\n")).len(), 0, "renders that are changed before they are compared");
        assert_eq!(found(&given("whole: &Sampled", EACH, "view")).len(), 0, "a parameter that is no drawn view");
        assert_eq!(found(&given("whole: &Rendered", EACH, moved)).len(), 0, "a parameter drawn from the part's origin");
        let evened = given("whole: &Rendered", EACH, "view").replace("check(&mut r, &all)", "let all = evened(all);\ncheck(&mut r, &all)");
        assert_eq!(found(&evened).len(), 0, "another local with the name of the whole view");
        for call in ["other::check(&mut r, &all)", "sheet.check(&mut r, &all)", "let check = |r, all| ();\ncheck(&mut r, &all)"] {
            let src = given("whole: &Rendered", EACH, "view").replace("check(&mut r, &all)", call);
            assert_eq!(found(&src).len(), 0, "a call of something else: {call}");
        }
        let production = format!("fn check(r: &mut Renderer) {{\n{DRAWN}{EACH}\n}}\n");
        assert!(lint_file("crates/x/src/lib.rs", &production, &Ctx::default()).iter().all(|h| h.rule.id() != "render-origin"));
    }

    #[test]
    fn a_reason_allows_the_comparison_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\n{DRAWN}{EACH}\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "render-origin").unwrap();
        assert!(touches(hit, Some(&[5].into())), "the line that draws the part");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let src = given("whole: &Rendered", EACH, "view");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "render-origin").unwrap();
        let passed = src.lines().position(|line| line.starts_with("let all")).unwrap() + 1;
        assert!(touches(hit, Some(&[passed].into())), "the test that passes the whole view");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("render-origin") && failed.contains("within one level"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow render-origin the art is flat\nassert_eq!(");
        assert!(found(&allowed).is_empty());
    }
}
