//! Brackets of right-to-left text. A line of type is gathered as the file draws it, while type holds its
//! characters as they are read: set right to left, a typed `(` is drawn as `)`. The ToUnicode map of a file
//! can name either one for a glyph, so the glyph's outline tells which bracket it draws.

use super::closed_subpaths;
use kurbo::{Affine, BezPath, ParamCurve, ParamCurveDeriv, ParamCurveExtrema, Point, Shape, common::GAUSS_LEGENDRE_COEFFS_8};
use std::collections::HashMap;
use vectorcraft_doc::ParaDirection;
use vectorcraft_text::mirrored_char;

/// The brackets and signs that point to the left or are closed there. The ones that mirror them do so at
/// the right.
const POINTS_LEFT: &str = "(<[{«‹⁽₍∈⊂⊆≤≪⟨⟪\u{2329}\u{3008}《【〔〖";

/// The least lean ([`Balance::lean`]), either way, that tells which way a glyph points. The brackets and signs
/// of nearly all text fonts have more, and symmetric outlines have none.
const LEAST_LEAN: f64 = 0.000_5;

/// The least [`tip`], either way, that tells which way a brace points.
const LEAST_TIP: f64 = 0.05;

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
    let turned = outline().and_then(|outline| points_left(c, &outline)).is_some_and(|left| left != POINTS_LEFT.contains(c));
    if turned { mirror.to_string() } else { text }
}

/// Does `outline`, drawn for `c` or its mirror, point to the left? `None`: it doesn't tell.
fn points_left(c: char, outline: &BezPath) -> Option<bool> {
    let balance = Balance::of(outline)?;
    // The heavy ends of a brace can outweigh its middle, so its tip tells.
    let (score, least) = if matches!(c, '{' | '}') { (tip(&balance.upright), LEAST_TIP) } else { (balance.lean, LEAST_LEAN) };
    (score.abs() >= least).then_some(score > 0.0)
}

/// The characters of `text`, in their order, with each bracket that is set right to left as the one that
/// mirrors it: those drawn become those typed, and those typed become those drawn.
pub(super) fn turned_brackets(text: &str) -> Vec<char> {
    let mut chars: Vec<char> = text.chars().collect();
    for (c, right_to_left) in chars.iter_mut().zip(vectorcraft_text::set_right_to_left(text, None)) {
        if right_to_left && let Some(mirror) = paired(*c) {
            *c = mirror;
        }
    }
    chars
}

/// The quotation marks that open a quotation in some languages and close it in others.
const QUOTES: &str = "«»‹›";

/// Types the brackets of a line that make pairs. `chars` are its characters as the file draws them, each with
/// a value of the caller's, and `turned` says for each one in which stretch it is set right to left, if it is:
/// the brackets of a pair in one such stretch change places, so each is typed as the other. A pair set left to
/// right stays. Characters that are `authored` are typed already, but one can be the partner of a bracket that
/// isn't. Returns which brackets are left: those without a partner that is set as they are ([`type_unpaired`]).
pub(crate) fn type_pairs(chars: &mut [(char, usize)], turned: &[Option<usize>], authored: &[bool]) -> Vec<bool> {
    let mut unpaired = vec![false; chars.len()];
    // The brackets that wait for the one that closes them, for each kind.
    let mut open: HashMap<char, Vec<usize>> = HashMap::new();
    let mut pairs = Vec::new();
    for (i, &(c, _)) in chars.iter().enumerate() {
        let Some(mirror) = paired(c) else { continue };
        if let Some(left) = unpaired.get_mut(i) {
            *left = authored.get(i) != Some(&true);
        }
        let (opens, quote) = (POINTS_LEFT.contains(c), QUOTES.contains(c));
        let partner = if opens && !quote { None } else { open.get_mut(&mirror).and_then(Vec::pop) };
        match partner {
            Some(partner) => pairs.push([partner, i]),
            None if opens || quote => open.entry(c).or_default().push(i),
            None => {}
        }
    }
    for pair in pairs {
        let [first, second] = pair.map(|i| turned.get(i).copied().flatten());
        if first != second {
            continue;
        }
        for i in pair {
            if let (Some((c, _)), Some(left)) = (chars.get_mut(i), unpaired.get_mut(i)) {
                *c = paired(*c).filter(|_| first.is_some()).unwrap_or(*c);
                *left = false;
            }
        }
    }
    unpaired
}

/// Types the brackets of a line that are `unpaired`, which `chars` holds as the file draws them. `order` is the
/// order in which the line is read, with the paragraph direction `direction`: where the layout then sets such
/// a bracket right to left, it draws the one that mirrors it, so that one is typed.
pub(crate) fn type_unpaired(chars: &mut [(char, usize)], order: &[usize], unpaired: &[bool], direction: ParaDirection) {
    if !unpaired.contains(&true) {
        return;
    }
    let left = |i: usize| unpaired.get(i) == Some(&true);
    // As the file draws them, these brackets can pair with one another in this order, which would set them
    // otherwise. A sign that pairs with nothing stands for each.
    let line: String = order.iter().filter_map(|&i| if left(i) { Some('|') } else { chars.get(i).map(|(c, _)| *c) }).collect();
    for (&i, right_to_left) in order.iter().zip(vectorcraft_text::set_right_to_left(&line, Some(direction))) {
        if right_to_left
            && left(i)
            && let Some((c, _)) = chars.get_mut(i)
            && let Some(mirror) = paired(*c)
        {
            *c = mirror;
        }
    }
}

/// How the ink of an outline is spread.
struct Balance {
    /// The outline with a horizontal shear that takes the slant of italic type off.
    upright: BezPath,
    /// How far its ink then lies to the right where it is far from its middle height, as a share of its box:
    /// above 0 for a shape that points to the left or is closed there, such as `(`, `[` or `<`, and below 0
    /// for its mirror image.
    lean: f64,
}

impl Balance {
    /// `None` for an outline with no area.
    fn of(outline: &BezPath) -> Option<Self> {
        // Integrate the curves directly so unequal subdivision cannot give a symmetric outline a lean.
        let samples: Vec<_> = closed_subpaths(outline)
            .segments()
            .flat_map(|segment| {
                let curve = segment.to_cubic();
                let derivative = curve.deriv();
                GAUSS_LEGENDRE_COEFFS_8.iter().map(move |&(weight, node)| {
                    let t = (node + 1.0) * 0.5;
                    (curve.eval(t), weight * 0.5 * derivative.eval(t).y)
                })
            })
            .collect();
        let area = integral(&samples, Point::ORIGIN, |x, _| x);
        let across = integral(&samples, Point::ORIGIN, |x, _| x * x / 2.0) / area;
        let center = Point::new(across, integral(&samples, Point::ORIGIN, |x, y| x * y) / area);
        let slant = integral(&samples, center, |x, y| x * x / 2.0 * y) / integral(&samples, center, |x, y| x * y * y);
        if !slant.is_finite() {
            return None;
        }
        let upright = Affine::skew(-slant, 0.0) * outline;
        let bounds = upright.bounding_box();
        let spread = integral(&samples, center, |x, y| (x * x / 2.0 - slant * y * x) * y * y);
        let lean = spread / area / (bounds.width() * bounds.height() * bounds.height());
        lean.is_finite().then_some(Self { upright, lean })
    }
}

/// How much nearer to its middle height `outline` stays at its left end than at its right one, as a share of its
/// height: above 0 for `{` and below 0 for `}`. The end with the tip touches its side only near the middle
/// height, and the other one touches it at the ends of the brace, or along a straight side. The ends of a brace
/// can be as wide as the brace and touch both sides: the end that comes nearest to the middle height tells then.
fn tip(outline: &BezPath) -> f64 {
    let bounds = outline.bounding_box();
    let near = 0.03 * bounds.width();
    // The nearest and the farthest point at each end.
    let (mut left, mut right) = ((f64::INFINITY, 0.0_f64), (f64::INFINITY, 0.0_f64));
    let along = || (0..=8).map(|i| f64::from(i) / 8.0);
    for p in outline.segments().flat_map(|seg| seg.extrema().into_iter().chain(along()).map(move |t| seg.eval(t))) {
        let off = (p.y - bounds.center().y).abs();
        if p.x <= bounds.x0 + near {
            left = (left.0.min(off), left.1.max(off));
        }
        if p.x >= bounds.x1 - near {
            right = (right.0.min(off), right.1.max(off));
        }
    }
    let [nearest, farthest] = [right.0 - left.0, right.1 - left.1].map(|apart| apart / bounds.height());
    let tip = if farthest.abs() >= LEAST_TIP { farthest } else { nearest };
    if tip.is_finite() { tip } else { 0.0 }
}

/// The integral of `along`(x, y) dy around the outline, with coordinates measured from `origin`.
/// By Green's theorem this integrates the x derivative of `along` over the area inside.
/// Along a cubic, the fourth-degree integrand times dy/dt has degree at most 14, so eight points suffice.
fn integral(samples: &[(Point, f64)], origin: Point, along: impl Fn(f64, f64) -> f64) -> f64 {
    samples
        .iter()
        .map(|&(point, weighted_dy)| {
            let at = point - origin;
            weighted_dy * along(at.x, at.y)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for slant in [0.0, 0.5] {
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
    fn a_weakly_leaning_inequality_is_the_one_its_outline_draws() {
        let mut outline = BezPath::new();
        outline.move_to((0.0, 4.0));
        for point in [(10.0, 2.0), (10.0, 4.0), (3.0, 5.0), (10.0, 6.0), (10.0, 8.0), (0.0, 6.0)] {
            outline.line_to(point);
        }
        outline.close_path();
        outline.move_to((0.0, 0.0));
        for point in [(6.0, 0.0), (6.0, 1.0), (0.0, 1.0)] {
            outline.line_to(point);
        }
        outline.close_path();

        let outline = Affine::skew(-1.0, 0.0) * outline;
        assert_eq!(as_drawn("≥".into(), || Some(outline)), "≤");
    }

    /// A brace whose heavy ends lie left of its thin stem, as in some display faces, is told by its tip.
    #[test]
    fn a_brace_with_heavy_ends_is_told_by_its_tip() {
        let mut brace = BezPath::new();
        brace.move_to((0.0, 50.0));
        for point in
            [(5.0, 48.0), (5.0, 10.0), (2.0, 10.0), (2.0, 0.0), (8.0, 0.0), (8.0, 100.0), (2.0, 100.0), (2.0, 90.0), (5.0, 90.0), (5.0, 52.0)]
        {
            brace.line_to(point);
        }
        brace.close_path();
        assert!(Balance::of(&brace).unwrap().lean < -LEAST_LEAN, "its ink leans the other way");
        for named in ["{", "}"] {
            assert_eq!(as_drawn(named.into(), || Some(brace.clone())), "{");
        }
    }

    /// The ends of a brace can be as wide as the brace, so that they touch both of its sides.
    #[test]
    fn a_brace_with_ends_as_wide_as_it_is_is_told_by_its_tip() {
        let mut brace = BezPath::new();
        brace.move_to((0.0, 50.0));
        for point in [
            (4.0, 48.0),
            (4.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
            (8.0, 0.0),
            (8.0, 10.0),
            (6.0, 10.0),
            (6.0, 90.0),
            (8.0, 90.0),
            (8.0, 100.0),
            (0.0, 100.0),
            (0.0, 90.0),
            (4.0, 90.0),
            (4.0, 52.0),
        ] {
            brace.line_to(point);
        }
        brace.close_path();
        for (outline, drawn) in [(brace.clone(), "{"), (Affine::FLIP_X * brace, "}")] {
            for named in ["{", "}"] {
                assert_eq!(as_drawn(named.into(), || Some(outline.clone())), drawn);
            }
        }
    }

    #[test]
    fn a_braces_curved_tip_is_found_at_its_extremum() {
        let mut brace = BezPath::new();
        brace.move_to((1.0, 490.0));
        brace.quad_to((-1.0, 500.0), (1.0, 510.0));
        for point in [
            (2.0, 520.0),
            (2.0, 980.0),
            (4.0, 1000.0),
            (3.0, 980.0),
            (3.0, 520.0),
            (2.0, 500.0),
            (3.0, 480.0),
            (3.0, 20.0),
            (4.0, 0.0),
            (2.0, 20.0),
            (2.0, 480.0),
        ] {
            brace.line_to(point);
        }
        brace.close_path();
        assert!(tip(&brace) > LEAST_TIP);
    }

    #[test]
    fn a_slanted_symmetric_outline_is_inconclusive() {
        let mut outline = BezPath::new();
        outline.move_to((0.0, 1.0));
        // Split one quadrant in half, so flattening need not preserve the oval's symmetry.
        outline.quad_to((-0.0025, 1.0), (-0.00375, 0.75));
        outline.quad_to((-0.005, 0.5), (-0.005, 0.0));
        outline.quad_to((-0.005, -1.0), (0.0, -1.0));
        outline.quad_to((0.005, -1.0), (0.005, 0.0));
        outline.quad_to((0.005, 1.0), (0.0, 1.0));
        outline.close_path();

        let outline = Affine::skew(0.9, 0.0) * outline;
        for named in ["(", ")"] {
            assert_eq!(as_drawn(named.into(), || Some(outline.clone())), named);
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

    /// A file names the characters of a ligature as they are typed; in the line they stand as drawn.
    #[test]
    fn a_ligature_with_a_bracket_joins_its_line_as_drawn() {
        for (named, drawn) in [("א)", "(א"), ("(א)", "(א)"), ("a)", "a)"), (")", ")")] {
            assert_eq!(crate::import::builder::visual_glyph_text(named.into()), drawn);
        }
    }
}
