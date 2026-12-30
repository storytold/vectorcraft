//! Strokes scaled more in one direction than in the other (#14058).
//!
//! SVG draws a stroke in its element's own space and transforms it with the shape (SVG 2 §13.5,
//! https://www.w3.org/TR/SVG2/painting.html#StrokeProperties), so an uneven scale or a skew makes it
//! thicker in one direction than in the other, and its dashes longer. A stroke in the document has
//! one width and one dash pattern: it comes in with the mean of the two scales and stays a stroke.
//! Where that shows, a warning says so.

use std::collections::HashMap;

use craft_geom::{Affine, BezPath};
use craft_svg::tree::usvg;
use kurbo::{ParamCurveArclen, PathEl};

/// The most objects the warning names.
const NAMED: usize = 3;

/// The strokes under an uneven scale read so far, for the import's warnings.
pub(super) struct Uneven {
    /// The page, and each pattern read.
    sheets: Vec<Sheet>,
    /// The one being read.
    at: usize,
    /// The mean scale from what is being read (a symbol's art) to its sheet.
    scale: f64,
    /// The sheet of each pattern, by its address in the usvg tree.
    patterns: HashMap<usize, usize>,
}

/// The strokes of the page or of a pattern's tile.
struct Sheet {
    /// How far off each is, in the sheet's units ([`off_by`]), and its object's name.
    strokes: Vec<(f64, Option<String>)>,
    /// The largest mean scale it is placed in the document with.
    placed: f64,
}

/// Where reading was before [`Uneven::enter_symbol`] or [`Uneven::enter_pattern`].
pub(super) struct Outer {
    at: usize,
    scale: f64,
}

/// The mean scale of `m`.
pub(super) fn mean(m: Affine) -> f64 {
    m.determinant().abs().sqrt()
}

/// How far the mean scale of `m` puts an edge of a stroke `width` wide, or the end of a dash `dash`
/// long, from where SVG draws it, at most.
pub(super) fn off_by(m: Affine, width: f64, dash: f64) -> f64 {
    let [a, b, c, d, ..] = m.as_coeffs();
    // The largest and smallest scale of `m`, its singular values.
    let half = (a * a + b * b + c * c + d * d) / 2.0;
    let det = m.determinant().abs();
    let root = (half * half - det * det).max(0.0).sqrt();
    let (most, least, mean) = ((half + root).sqrt(), (half - root).max(0.0).sqrt(), mean(m));
    (most - mean).max(mean - least) * dash.max(width / 2.0)
}

/// The longest dash `stroke` draws along `path` (both in the stroke's own units), or draws along it as
/// it comes in, the path mapped by `m` and the dashes at its mean scale. 0 without dashes, and when
/// neither line is cut: each subpath is then all drawn or all left out.
pub(super) fn longest_dash(stroke: &usvg::Stroke, path: &BezPath, m: Affine) -> f64 {
    let Some(dashes) = stroke.dasharray() else { return 0.0 };
    // The dashes start again on each subpath, so the longest one is cut when any is, and shows the
    // longest dash.
    let drawn = |path: &BezPath, scale: f64| longest_drawn(dashes, stroke.dashoffset().into(), longest_subpath(path) / scale);
    drawn(path, 1.0).max(drawn(&(m * path), mean(m)))
}

/// The length of the longest subpath of `path`.
fn longest_subpath(path: &BezPath) -> f64 {
    let mut subpaths: Vec<BezPath> = vec![];
    for el in path.elements() {
        match subpaths.last_mut() {
            Some(last) if !matches!(el, PathEl::MoveTo(_)) => last.push(*el),
            _ => subpaths.push(BezPath::from_vec(vec![*el])),
        }
    }
    subpaths.iter().map(|p| p.segments().map(|s| s.arclen(1e-2)).sum::<f64>()).fold(0.0, f64::max)
}

/// The longest piece that `dashes` (a dash and a gap in turn, as usvg gives them) draw of a line
/// `length` long, starting `offset` into them. Dashes with no gap between them are one piece. 0 when
/// the line isn't cut: no gap shows on it, or nothing else does.
fn longest_drawn(dashes: &[f32], offset: f64, length: f64) -> f64 {
    let period: f64 = dashes.iter().map(|d| f64::from(*d)).sum();
    if !(period > 0.0 && period.is_finite() && length.is_finite() && offset.is_finite()) {
        return 0.0;
    }
    let mut at = -offset.rem_euclid(period);
    // Every dash is drawn whole at least once by then.
    let end = length.min(at + 3.0 * period);
    // Where the piece being drawn started, the longest one, and whether a gap showed. What an end of the
    // line leaves of a gap doesn't show below a thousandth of the line: rounding leaves as much after a
    // dash as long as the line.
    let (mut from, mut longest, mut cut) = (None, 0.0f64, false);
    for (i, d) in dashes.iter().enumerate().cycle() {
        if at >= end {
            break;
        }
        let next = at + f64::from(*d);
        let on_line = next.min(length) - at.max(0.0);
        if i % 2 == 0 {
            from.get_or_insert(at.max(0.0));
        } else if next > at {
            longest = longest.max(from.take().map_or(0.0, |from| at.min(length) - from));
            cut |= (at >= 0.0 && next <= length) || on_line > length / 1000.0;
        }
        at = next;
    }
    longest = longest.max(from.map_or(0.0, |from| at.min(length) - from));
    if cut { longest } else { 0.0 }
}

impl Default for Uneven {
    fn default() -> Self {
        Uneven { sheets: vec![Sheet { strokes: vec![], placed: 1.0 }], at: 0, scale: 1.0, patterns: HashMap::new() }
    }
}

impl Uneven {
    /// Keep a stroke that is `off` ([`off_by`]) in the units being read, of the object `name`.
    pub(super) fn note(&mut self, off: f64, name: Option<String>) {
        let off = off * self.scale;
        if let Some(sheet) = self.sheets.get_mut(self.at).filter(|_| off.is_finite() && off > 0.0) {
            sheet.strokes.push((off, name));
        }
    }

    /// Start reading the art of a symbol placed by `xf`.
    pub(super) fn enter_symbol(&mut self, xf: Affine) -> Outer {
        let outer = Outer { at: self.at, scale: self.scale };
        self.scale *= mean(xf);
        outer
    }

    /// Stop reading what was entered from `outer`.
    pub(super) fn leave(&mut self, outer: Outer) {
        (self.at, self.scale) = (outer.at, outer.scale);
    }

    /// How many strokes are kept of what is being read.
    pub(super) fn kept(&self) -> usize {
        self.sheets.get(self.at).map_or(0, |sheet| sheet.strokes.len())
    }

    /// Keep only the first `kept` of them: the art after them is read again.
    pub(super) fn forget_after(&mut self, kept: usize) {
        if let Some(sheet) = self.sheets.get_mut(self.at) {
            sheet.strokes.truncate(kept);
        }
    }

    /// The pattern at address `key` is placed by `xf`: its art, read once, shows at that scale too. (A
    /// pattern in another's art keeps the other's scale of when that art was read.)
    pub(super) fn place_pattern(&mut self, key: usize, xf: Affine) {
        let scale = self.sheets.get(self.at).map_or(1.0, |s| s.placed) * self.scale * mean(xf);
        let new = self.sheets.len();
        let at = *self.patterns.entry(key).or_insert(new);
        if at == new {
            self.sheets.push(Sheet { strokes: vec![], placed: scale });
        } else if let Some(sheet) = self.sheets.get_mut(at) {
            sheet.placed = sheet.placed.max(scale);
        }
    }

    /// Start reading the art of the pattern at address `key`, placed before.
    pub(super) fn enter_pattern(&mut self, key: usize) -> Outer {
        let outer = Outer { at: self.at, scale: self.scale };
        (self.at, self.scale) = (self.patterns.get(&key).copied().unwrap_or(self.at), 1.0);
        outer
    }

    /// The warning about the strokes whose mean width shows in a drawing `size` points wide or high
    /// (the larger): those off by a pixel or more in the whole drawing shown 1,000 pixels large, or by
    /// half a point, about a pixel at 100%. `None` when there are none.
    pub(super) fn warning(&self, size: f64) -> Option<String> {
        let least = (size / 1000.0).min(0.5);
        let (mut count, mut names) = (0usize, vec![]);
        // Whether a stroke counted is of an object that isn't named.
        let mut more = false;
        for (_, name) in self.sheets.iter().flat_map(|sheet| sheet.strokes.iter().filter(move |s| s.0 * sheet.placed >= least)) {
            count += 1;
            match name {
                Some(name) if names.contains(&name) => {}
                Some(name) if names.len() < NAMED => names.push(name),
                _ => more = true,
            }
        }
        let named = !names.is_empty();
        let mut names: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
        if named && more {
            names.push("…".to_string());
        }
        let names = names.join(", ");
        Some(match (count, named) {
            (0, _) => return None,
            (1, false) => "a stroke scaled more in one direction than in the other came in with one width, the mean of the two".to_string(),
            (1, true) => format!("a stroke scaled more in one direction than in the other came in with one width, the mean of the two: {names}"),
            (n, false) => format!("{n} strokes scaled more in one direction than in the other came in with one width each, the mean of the two"),
            (n, true) => {
                format!("{n} strokes scaled more in one direction than in the other came in with one width each, the mean of the two: {names}")
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a line of 100 draws, from the SVG rules for `stroke-dasharray` and `stroke-dashoffset`
    /// (<https://www.w3.org/TR/SVG2/painting.html#StrokeDashing>): the longest piece, and 0 for a line
    /// that is whole or empty.
    #[test]
    fn the_longest_dash_drawn_follows_the_pattern_along_the_line() {
        for (dashes, offset, expected) in [
            (&[30.0, 10.0][..], 0.0, 30.0),
            // Only what is drawn counts: not a gap, nor a dash past the end.
            (&[0.1, 1000.0], 0.0, 0.1),
            (&[20.0, 90.0, 500.0, 10.0], 0.0, 20.0),
            // The end of the line cuts a dash, and so does its start.
            (&[60.0, 20.0], 0.0, 60.0),
            (&[60.0, 20.0], 50.0, 60.0),
            (&[80.0, 20.0], 50.0, 50.0),
            // Whole or empty lines, with an offset before, in and past the pattern.
            (&[1000.0, 1000.0], 0.0, 0.0),
            (&[1000.0, 1000.0], 1000.0, 0.0),
            (&[1000.0, 1000.0], 950.0, 50.0),
            (&[1000.0, 1000.0], -50.0, 50.0),
            (&[1000.0, 1000.0], 2000.0, 0.0),
            (&[100.0, 100.0], 0.0, 0.0),
            // Without gaps the dashes are one line, and one dash across a gap of 0.
            (&[10.0, 0.0], 0.0, 0.0),
            (&[10.0, 0.0, 20.0, 5.0], 0.0, 30.0),
            // Dots have no length.
            (&[0.0, 10.0], 0.0, 0.0),
        ] {
            let got = longest_drawn(dashes, offset, 100.0);
            assert!((got - expected).abs() < 1e-5, "{dashes:?} from {offset}: {got}, not {expected}");
        }
        // An offset past what a number holds, as usvg reads `1e39`, and an endless line.
        assert_eq!(longest_drawn(&[5.0, 5.0], f64::INFINITY, 100.0), 0.0);
        assert_eq!(longest_drawn(&[5.0, 5.0], 0.0, f64::INFINITY), 0.0);
        // Tiny dashes on a long line take no longer than a few periods.
        assert!((longest_drawn(&[1e-6, 1e-6], 0.0, 1e12) - 1e-6).abs() < 1e-9);
    }
}
