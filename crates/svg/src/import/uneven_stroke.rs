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

/// The longest dash of `stroke` along `path` (in the stroke's units), no longer than its longest
/// subpath where a dash starts or ends: the dashes start again on each. 0 when there is none, as each
/// is then all drawn or all left out.
pub(super) fn longest_dash(stroke: &usvg::Stroke, path: &BezPath) -> f64 {
    let Some(dashes) = stroke.dasharray() else { return 0.0 };
    let period: f64 = dashes.iter().map(|d| f64::from(*d)).sum();
    // How much is left of the dash or gap a subpath starts in.
    let mut left = -(f64::from(stroke.dashoffset()).rem_euclid(period));
    for d in dashes {
        left += f64::from(*d);
        if left > 0.0 {
            break;
        }
    }
    let mut subpaths: Vec<BezPath> = vec![];
    for el in path.elements() {
        match subpaths.last_mut() {
            Some(last) if !matches!(el, PathEl::MoveTo(_)) => last.push(*el),
            _ => subpaths.push(BezPath::from_vec(vec![*el])),
        }
    }
    let lengths = subpaths.iter().map(|p| p.segments().map(|s| s.arclen(1e-2)).sum::<f64>());
    let length = lengths.filter(|length| left < *length).fold(0.0, f64::max);
    dashes.iter().fold(0.0f64, |longest, d| longest.max((*d).into())).min(length)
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
        for (_, name) in self.sheets.iter().flat_map(|sheet| sheet.strokes.iter().filter(move |s| s.0 * sheet.placed >= least)) {
            count += 1;
            if let Some(name) = name.as_ref().filter(|n| names.len() < NAMED && !names.contains(n)) {
                names.push(name);
            }
        }
        let what = match count {
            0 => return None,
            1 => "a stroke scaled more in one direction than in the other came in with one width, the mean of the two".to_string(),
            n => format!("{n} strokes scaled more in one direction than in the other came in with one width each, the mean of the two"),
        };
        let more = if count > names.len() { ", …" } else { "" };
        let names: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
        Some(if names.is_empty() { what } else { format!("{what}: {}{more}", names.join(", ")) })
    }
}
