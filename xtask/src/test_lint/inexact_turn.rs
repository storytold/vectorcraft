//! The `inexact-turn` rule: a rotation by an angle in degrees that is made from radians.
//!
//! `Affine::rotate(angle.to_radians())` takes the sine and the cosine of the angle in radians. π has no
//! exact value in an `f64`, so the cosine of a quarter turn is 6e-17 and the sine of a half turn is
//! 1.2e-16. The turned art gets that much shear: a rectangle that was square to the page no longer is, and
//! a box that starts at 0 starts at -3.55e-15. `craft_geom::rotate_deg(angle)` is exact at quarter turns
//! and gives the same transform as before at every other angle.
//!
//! In code that ships, the rule reports `Affine::rotate` and `Affine::rotate_about` when the angle is
//!
//! - an expression in degrees, `….to_radians()`, also with a `-` in front of it;
//! - a local whose `let` gives it such a value;
//! - `PI` or `FRAC_PI_2`.
//!
//! It does not report a number that is no quarter turn (`30f64.to_radians()`), an angle that is measured
//! in radians (`v.atan2()`), or a transform that the code puts together from `sin_cos()`.

use std::cell::OnceCell;

use super::flow::{Source, Span, arguments, callables, receiver, source, unborrowed};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, char_before, contains, ident_char, is_ident, norm, words};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"Affine::rotate") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = OnceCell::new();
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if method || !matches!(name.as_str(), "rotate" | "rotate_about") {
            continue;
        }
        let Some(start) = at.checked_sub(b"Affine::".len()) else { continue };
        if &m[start..at] != b"Affine::" || char_before(m, start).is_some_and(ident_char) {
            continue;
        }
        let Some(&angle) = arguments(m, at).first() else { continue };
        let (from, to) = unsigned(m, angle);
        let local = || {
            let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident))?;
            match source(m, all.get_or_init(|| callables(m)), name, at)? {
                Source::Let(value) if in_degrees(m, value) => Some(value),
                _ => None,
            }
        };
        let written = in_degrees(m, (from, to)) || is_quarter_turn(m, (from, to));
        let Some(value) = written.then_some((from, to)).or_else(local) else { continue };
        let mut hit =
            file.hit(at, Rule::InexactTurn, "", format!("`Affine::{name}` takes an angle in radians, which is not exact at a quarter turn"));
        hit.last = file.lines.of(angle.1);
        // The value of a local can be on the lines above.
        hit.gates.extend(file.lines.of(value.0)..=file.lines.of(value.1));
        hits.push(hit);
    }
    hits
}

/// The expression without the space around it and the `-` in front of it.
fn unsigned(m: &[u8], span: Span) -> Span {
    let (from, to) = unborrowed(m, span);
    if m[from..to].starts_with(b"-") { unborrowed(m, (from + 1, to)) } else { (from, to) }
}

/// Whether the whole expression turns an angle in degrees into radians: `self.angle.to_radians()`. A
/// number counts when it is a quarter turn.
fn in_degrees(m: &[u8], span: Span) -> bool {
    let (from, to) = unsigned(m, span);
    let Some(&call) = words(m, b"to_radians", from, to).last() else { return false };
    let (start, end) = receiver(m, call);
    if start != from || norm(&m[call..to]) != "to_radians()" {
        return false;
    }
    let angle = norm(&m[start..end]);
    number(angle.trim_matches(['(', ')']).trim_start_matches('-')).is_none_or(|degrees| degrees != 0.0 && degrees % 90.0 == 0.0)
}

/// The value of a number written out: `90`, `90.0_f64`, `90f64`.
fn number(text: &str) -> Option<f64> {
    let digits = text.trim_end_matches("f64").trim_end_matches("f32").replace('_', "");
    digits.starts_with(|c: char| c.is_ascii_digit()).then(|| digits.parse().ok()).flatten()
}

/// Whether the expression is `PI` or `FRAC_PI_2`, with or without a path.
fn is_quarter_turn(m: &[u8], (from, to): Span) -> bool {
    let path = &m[from..to];
    path.iter().all(|&c| is_ident(c) || c == b':') && matches!(norm(path).rsplit("::").next(), Some("PI" | "FRAC_PI_2"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "inexact-turn").collect()
    }

    const NONE: [usize; 0] = [];

    /// The lines of the hits in a function with the body `body`, which starts on line 2.
    fn lines(body: &str) -> Vec<usize> {
        hits_in("crates/x/src/place.rs", &format!("fn place(grid: &Grid, angle: f64, c: Point) -> Affine {{\n{body}\n}}\n"))
            .iter()
            .map(|h| h.line)
            .collect()
    }

    #[test]
    fn a_rotation_by_degrees_in_radians_is_reported() {
        for body in [
            "Affine::rotate(angle.to_radians())",
            "Affine::rotate(-grid.angle.to_radians())",
            "kurbo::Affine::rotate((grid.end - angle).to_radians())",
            "Affine::rotate_about(-angle.to_radians(), c)",
            "Affine::translate(v) * Affine::rotate(f64::from(grid.turn).to_radians())",
            "Affine::rotate(self.pop()?.to_radians())",
            "Affine::rotate(90f64.to_radians())",
            "Affine::rotate((-180.0_f64).to_radians())",
            "Affine::rotate(PI)",
            "Affine::rotate_about(-std::f64::consts::FRAC_PI_2, c)",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
    }

    #[test]
    fn a_local_in_radians_is_followed_to_its_degrees() {
        assert_eq!(lines("let t = -angle.to_radians();\nAffine::rotate(t)"), [3]);
        assert_eq!(lines("let t = angle.to_radians();\nAffine::rotate_about(-t, c)"), [3]);
        assert_eq!(lines("let t = (c - grid.at).atan2();\nAffine::rotate(t)"), NONE);
        assert_eq!(lines("let t = angle.to_radians();\nlet t = t.sin();\nAffine::rotate(t)"), NONE, "the later value");
        assert_eq!(lines("let mut t = 90f64.to_radians();\nt *= 0.5;\nAffine::rotate(t)"), NONE, "half of it");
        assert_eq!(lines("let t = 90f64.to_radians();\nif t <= limit {}\nAffine::rotate(t)"), [4], "only read");
    }

    #[test]
    fn a_local_keeps_its_degrees_when_no_code_before_the_rotation_changes_it() {
        let turned = |between: &str| lines(&format!("let mut t = 90f64.to_radians(); {between}\nAffine::rotate(t)"));
        for between in [
            "let f = || { t *= 0.5; }; drop(f);",
            "let f = || t *= 0.5; std::mem::drop(f);",
            "let mut f = || { t *= 0.5; };",
            "let _ = || { t *= 0.5; };",
            "drop(|| { t *= 0.5; });",
            "let mut f = || t = 0.5; let g = || f(); drop(g);",
            "let mut f = || t *= 0.5; let mut g = || { f(); f(); }; let h = || { g(); g(); }; drop(h);",
            "let f = || t *= 0.5; grid.f(); drop(f);",
            "let mut f = move || { t *= 0.5; }; f();",
            "grid.each(move |n| t *= n);",
            "let f = || { t *= 0.5; }; { let f = || grid.show(); f(); }",
            "{ let mut t = 1.0; t += 1.0; }",
            "if grid.wide { let mut t = 2.0; t = grid.width; }",
            "grid.each(|mut t| { t *= 0.5; });",
        ] {
            assert_eq!(turned(between), [3], "{between}");
        }
        for between in [
            "let mut f = || { t *= 0.5; }; f();",
            "let mut f = || t *= 0.5; grid.run(&mut f);",
            "let f = || t *= 0.5; crate::mem::drop(f);",
            "let mut f = || t *= 0.5; 'outlet: loop { break 'outlet f(); }",
            "let mut f = || t *= 0.5; let mut g = || f(); g();",
            "grid.each(|n| t *= n);",
            "grid.each(|n| { t *= n; });",
            "match grid.kind { Kind::Half => t *= 0.5, _ => {} }",
            "{ t += 1.0; }",
            "{ let mut t = 1.0; t += 1.0; } t *= 0.5;",
        ] {
            assert_eq!(turned(between), NONE, "{between}");
        }
        assert_eq!(lines("let mut t = 90f64.to_radians();\nlet f = || {\nt *= 0.5;\nAffine::rotate(t)\n};\nf()"), NONE, "both in the closure");
        let turns = "let mut t = 90f64.to_radians();\nfor last in [false, true] {\nlet mut f = || t *= 0.5;\nif last {\nreturn Affine::rotate(t);\n}\nf();\n}\nAffine::IDENTITY";
        assert_eq!(lines(turns), NONE, "the turn before halves it");
        let own_drop = "fn drop(mut f: impl FnMut()) {\nf();\n}\nfn place() -> Affine {\nlet mut t = 90f64.to_radians();\nlet f = || t *= 0.5;\ndrop(f);\nAffine::rotate(t)\n}\n";
        assert_eq!(hits_in("crates/x/src/place.rs", own_drop), [], "a function of the file runs it");
        let imported = own_drop.replace("fn drop(mut f: impl FnMut()) {\nf();\n}", "use crate::each::run as drop;");
        assert_ne!(imported, own_drop);
        assert_eq!(hits_in("crates/x/src/place.rs", &imported), [], "a function of another file runs it");
    }

    #[test]
    fn exact_turns_and_other_angles_are_not_reported() {
        for body in [
            "craft_geom::rotate_deg(angle)",
            "Affine::rotate(angle)",
            "Affine::rotate(grid.radians)",
            "Affine::rotate(grid.radians + std::f64::consts::PI)",
            "Affine::rotate(30f64.to_radians())",
            "Affine::rotate((-22.5_f64).to_radians())",
            "Affine::rotate(0.0)",
            "Affine::rotate(grid.start + angle.to_radians())",
            "Affine::rotate(angle.to_radians().min(1.0))",
            "Affine::rotate((c - grid.at).atan2())",
            "painter.rotate(angle.to_radians())",
            "Rot2::rotate(angle.to_radians())",
            "MyAffine::rotate(angle.to_radians())",
        ] {
            assert_eq!(lines(body), NONE, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = "fn turn(angle: f64) -> Affine {\nAffine::rotate(angle.to_radians())\n}\n";
        assert_eq!(hits_in("crates/x/src/lib.rs", src).len(), 1);
        for path in ["crates/x/src/tests.rs", "crates/x/tests/turn.rs", "crates/x/examples/turn.rs", "xtask/src/turn.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_covers_the_angle_and_takes_a_reason() {
        let src = "fn turn(g: &Grid, c: Point) -> Affine {\nlet t = g.angle.to_radians();\nlet n = 1;\nAffine::rotate_about(\n    t,\n    c,\n)\n}\n";
        let found = hits_in("crates/x/src/lib.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(4, 5)]);
        assert!(touches(&found[0], Some(&[2].into())), "the value of the local");
        assert!(!touches(&found[0], Some(&[3].into())), "another line of the function");
        let long = hits_in("crates/x/src/lib.rs", &src.replace("g.angle.to_radians()", "g\n.angle\n.to_radians()"));
        let changed: Vec<usize> = (1..=6).filter(|line| touches(&long[0], Some(&[*line].into()))).collect();
        assert_eq!(changed, [2, 3, 4, 6], "all lines of the value, and the rotation");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("inexact-turn") && failed.contains("rotate_deg"), "{failed}");
        let allowed = src.replace("Affine::rotate_about", "// test-lint: allow inexact-turn the angle is never a quarter turn\nAffine::rotate_about");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/x/src/lib.rs", &allowed), []);
    }
}
