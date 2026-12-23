//! Strokes scaled more in one direction than in the other (#14058).
//!
//! SVG draws a stroke in its element's own space and transforms it with the shape (SVG 2 §13.5,
//! https://www.w3.org/TR/SVG2/painting.html#StrokeProperties), so an uneven scale or a skew makes it
//! thicker in one direction than in the other, and its dashes longer. A stroke in the document has
//! one width and one dash pattern: it comes in with the mean of the two scales and stays a stroke.
//! Where that shows, a warning says so.

use std::collections::HashSet;

use craft_geom::Affine;

/// The most objects the warning names.
const NAMED: usize = 3;

/// The strokes whose mean width shows, for the import's warnings.
#[derive(Default)]
pub(super) struct Uneven {
    /// Each stroke once, by the address of its object in the usvg tree: art that turns out not to
    /// stand for a symbol is read twice.
    strokes: HashSet<usize>,
    names: Vec<String>,
}

/// How far, in the document, the mean scale of `m` puts an edge of a stroke `width` wide, or the end
/// of a dash `dash` long, from where SVG draws it, at most.
pub(super) fn off_by(m: Affine, width: f64, dash: f64) -> f64 {
    let [a, b, c, d, ..] = m.as_coeffs();
    // The largest and smallest scale of `m`, its singular values.
    let half = (a * a + b * b + c * c + d * d) / 2.0;
    let det = m.determinant().abs();
    let root = (half * half - det * det).max(0.0).sqrt();
    let (most, least, mean) = ((half + root).sqrt(), (half - root).max(0.0).sqrt(), det.sqrt());
    (most - mean).max(mean - least) * dash.max(width / 2.0)
}

impl Uneven {
    /// Count a stroke that is `off` ([`off_by`]) in a drawing `size` points wide or high (the larger).
    /// It counts from one pixel up in the whole drawing shown 1,000 pixels large, or from half a
    /// point, about a pixel at 100%. `at` is the address of its object, and `name` its name, when it
    /// has one.
    pub(super) fn note(&mut self, off: f64, size: f64, at: usize, name: Option<&str>) {
        if !off.is_finite() || off < (size / 1000.0).min(0.5) || !self.strokes.insert(at) {
            return;
        }
        if self.names.len() < NAMED {
            self.names.extend(name.map(|n| format!("'{n}'")).filter(|n| !self.names.contains(n)));
        }
    }

    /// The warning about the strokes counted; `None` when there are none.
    pub(super) fn warning(&self) -> Option<String> {
        let what = match self.strokes.len() {
            0 => return None,
            1 => "a stroke scaled more in one direction than in the other came in with one width, the mean of the two".to_string(),
            n => format!("{n} strokes scaled more in one direction than in the other came in with one width each, the mean of the two"),
        };
        let more = if self.strokes.len() > self.names.len() { ", …" } else { "" };
        Some(if self.names.is_empty() { what } else { format!("{what}: {}{more}", self.names.join(", ")) })
    }
}
