//! Brackets of right-to-left text. A line of type is gathered as the file draws it, while type holds its
//! characters as they are read: set right to left, a typed `(` is drawn as `)`. The ToUnicode map of a file
//! can name either one for a glyph, so the glyph's outline tells which bracket it draws.

use kurbo::{BezPath, PathEl, Point, Shape};
use vectorcraft_text::mirrored_char;

/// The brackets and signs that point to the left or are closed there. The ones that mirror them do so at
/// the right.
const POINTS_LEFT: &str = "(<[{«‹⁽₍∈⊂⊆≤≪⟨⟪\u{2329}\u{3008}《【〔〖";

/// The least [`lean`], either way, that tells which way a glyph points.
const LEAST_LEAN: f64 = 0.002;

/// The character that mirrors `c`, when `c` is one of the brackets and signs that an outline tells apart.
fn paired(c: char) -> Option<char> {
    mirrored_char(c).filter(|m| POINTS_LEFT.contains([c, *m]))
}

/// `text`, which the file gives for a glyph, as the glyph's `outline` draws it: a single bracket whose
/// outline points the other way becomes the one that mirrors it. `None`: the outline isn't to be compared.
pub(super) fn as_drawn(text: String, outline: impl FnOnce() -> Option<BezPath>) -> String {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return text };
    let Some(mirror) = paired(c) else { return text };
    let lean = outline().map_or(0.0, |outline| lean(&outline));
    if lean.abs() >= LEAST_LEAN && (lean > 0.0) != POINTS_LEFT.contains(c) { mirror.to_string() } else { text }
}

/// The characters of `text`, in their order, with each bracket that is set right to left as the one that
/// mirrors it: those drawn become those typed, and those typed become those drawn.
pub(crate) fn turned_brackets(text: &str) -> Vec<char> {
    let mut chars: Vec<char> = text.chars().collect();
    for (c, right_to_left) in chars.iter_mut().zip(vectorcraft_text::set_right_to_left(text)) {
        if right_to_left && let Some(mirror) = paired(*c) {
            *c = mirror;
        }
    }
    chars
}

/// How far the ink of `outline` lies to the right where it is far from its middle height, as a share of its
/// box: above 0 for a shape that points to the left or is closed there, such as `(`, `[` or `<`, and
/// below 0 for its mirror image. A slant hardly changes it. 0: the outline has no area.
fn lean(outline: &BezPath) -> f64 {
    let bounds = outline.bounding_box();
    let edges = edges(outline, 0.002 * (bounds.width() + bounds.height()));
    let area = integral(&edges, Point::ORIGIN, |x, _| x);
    let center = Point::new(integral(&edges, Point::ORIGIN, |x, _| x * x / 2.0) / area, integral(&edges, Point::ORIGIN, |x, y| x * y) / area);
    let lean = integral(&edges, center, |x, y| x * x / 2.0 * y * y) / area / (bounds.width() * bounds.height() * bounds.height());
    if lean.is_finite() { lean } else { 0.0 }
}

/// The straight edges of `outline`, flattened to within `tolerance`, with each of its parts closed.
fn edges(outline: &BezPath, tolerance: f64) -> Vec<(Point, Point)> {
    let mut edges = vec![];
    let (mut start, mut last) = (Point::ORIGIN, Point::ORIGIN);
    kurbo::flatten(outline, tolerance.max(1e-6), |el| match el {
        PathEl::MoveTo(p) => {
            edges.push((last, start));
            (start, last) = (p, p);
        }
        PathEl::LineTo(p) => {
            edges.push((last, p));
            last = p;
        }
        _ => {
            edges.push((last, start));
            last = start;
        }
    });
    edges.push((last, start));
    edges
}

/// The integral of `along`(x, y) dy round `edges`, with x and y measured from `origin`. By Green's theorem
/// it is the integral over the area inside of what `along` is the antiderivative of in x. It is exact for
/// polynomials of up to the fifth degree.
fn integral(edges: &[(Point, Point)], origin: Point, along: impl Fn(f64, f64) -> f64) -> f64 {
    // Gauss-Legendre points on 0..1, with their weights.
    const POINTS: [(f64, f64); 3] = [(0.112_701_665_379_258_3, 5.0 / 18.0), (0.5, 8.0 / 18.0), (0.887_298_334_620_741_7, 5.0 / 18.0)];
    let edge = |&(from, to): &(Point, Point)| {
        let mean: f64 = POINTS
            .iter()
            .map(|&(t, weight)| {
                let at = from.lerp(to, t) - origin;
                weight * along(at.x, at.y)
            })
            .sum();
        mean * (to.y - from.y)
    };
    edges.iter().map(edge).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Affine;

    /// The glyph of `c` in Source Serif 4, y up.
    fn glyph(c: char) -> BezPath {
        let db = vectorcraft_text::FontDb::global();
        let face = db.face("Source Serif 4", "Regular").unwrap();
        let glyph = face.glyph_for(c);
        assert_ne!(glyph, 0, "{c}");
        Affine::FLIP_Y * db.outline(&face, glyph).as_ref().clone()
    }

    /// A bracket named as the other of its pair becomes the one that its outline draws, also slanted; one
    /// named as it is drawn stays, and so do other characters and glyphs that show nothing.
    #[test]
    fn a_bracket_is_the_one_its_outline_draws() {
        for (left, right) in [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('«', '»'), ('‹', '›'), ('≤', '≥')] {
            for slant in [0.0, 0.3] {
                for (drawn, other) in [(left, right), (right, left)] {
                    let outline = Affine::skew(slant, 0.0) * glyph(drawn);
                    for named in [drawn, other] {
                        let shown = as_drawn(named.to_string(), || Some(outline.clone()));
                        assert_eq!(shown, drawn.to_string(), "{drawn} named {named}, slant {slant}");
                    }
                }
            }
        }
        for (named, outline) in [("E", Some(glyph('('))), ("()", Some(glyph('('))), (")", Some(BezPath::new())), (")", Some(glyph('|'))), (")", None)]
        {
            assert_eq!(as_drawn(named.into(), || outline.clone()), named, "{outline:?}");
        }
    }

    #[test]
    fn only_brackets_set_right_to_left_are_typed_mirrored() {
        let typed = |visual: &str| turned_brackets(visual).into_iter().collect::<String>();
        assert_eq!(typed("(םולש) [א]"), ")םולש( ]א[");
        assert_eq!(typed("abc (def) (א"), "abc (def) (א", "a bracket after Latin text is set left to right");
        assert_eq!(typed("(plain)"), "(plain)");
        // Its outline doesn't tell which one a map names, so it stays as the file has it.
        assert_eq!(typed("√א"), "√א");
    }
}
