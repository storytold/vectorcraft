//! The look of letters, for finding fonts that resemble outlined lettering without having their
//! files. A letter's area is measured over its bounding box ([`LetterShape`]): sixteen numbers that
//! stay the same however the outline is built, wherever it lies and whatever its size. A table
//! ([`LetterShapes`]) holds those of the Latin letters and digits of many faces, and
//! [`LetterShapes::similar`] lists the families whose letters come closest to the shapes of a
//! selection. The measure, the limits and the table's format are VectorCraft's own.

use kurbo::{BezPath, PathEl, Point, Shape};
use vectorcraft_doc::cancel::{self, Cancelled};

use crate::retype::MAX_ELEMENTS;

/// The characters a table measures of each face, in order.
pub const CHARS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
/// How many characters [`CHARS`] has.
const LETTERS: usize = 62;
/// The highest order of the moments measured.
const ORDER: usize = 4;
/// The numbers of one shape: its moments up to [`ORDER`], then its proportion.
const VALUES: usize = (ORDER + 1) * (ORDER + 2) / 2 + 1;
/// The lines a shape is read along.
const ROWS: usize = 64;
/// Points of a flattened outline past which it is not measured.
const MAX_POINTS: usize = 65_536;
/// Fewer different shapes than this say too little about a font: nothing is listed for them.
pub const MIN_SHAPES: usize = 3;
/// The most different shapes compared: the first ones given.
pub const MAX_SHAPES: usize = 64;
/// Shapes closer than this are one letter drawn twice, as in a traced picture, and count once.
const SAME_LETTER: f64 = 0.03;
/// The largest mean distance of a family listed. Letters read from a 40 pixel high picture of a face
/// lie about 0.05 from the face's own, and shapes that are not Latin letters 0.07 or more.
pub const MAX_DISTANCE: f64 = 0.07;
/// Half the maximum mean distance for treating two faces' letters as the same.
const ALIKE: f64 = 0.005;
/// The most one shape adds to a face's distance, so a shape that is no letter does not outweigh the
/// letters beside it.
const SHAPE_CAP: f64 = 0.5;
/// Most faces a table holds.
const MAX_FACES: usize = 65_536;
/// The first bytes of a table.
const MAGIC: &[u8; 4] = b"VLS1";
/// Marks a character a face has no outline for: no measured value is it.
const NONE: i8 = i8::MIN;

/// What a shape looks like: its area's Legendre moments over its bounding box and the box's
/// proportion, each rounded to a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LetterShape([i8; VALUES]);

/// The Legendre polynomials of orders 0 to `ORDER` + 1 at `x`.
fn legendre(x: f64) -> [f64; ORDER + 2] {
    let mut p = [1.0; ORDER + 2];
    p[1] = x;
    for n in 1..=ORDER {
        let k = n as f64;
        p[n + 1] = ((2.0 * k + 1.0) * x * p[n] - k * p[n - 1]) / (k + 1.0);
    }
    p
}

/// An antiderivative at `x` of the Legendre polynomial of each order up to `ORDER`.
fn integral(x: f64) -> [f64; ORDER + 1] {
    let p = legendre(x);
    let mut out = [x; ORDER + 1];
    for (n, o) in out.iter_mut().enumerate().skip(1) {
        *o = (p[n + 1] - p[n - 1]) / (2.0 * n as f64 + 1.0);
    }
    out
}

/// The coverage and the proportion range twice as far as the other values, at half their precision.
fn coarse(at: usize) -> bool {
    at == 0 || at + 1 == VALUES
}

/// `path`'s contours as straight edges in its box `b`, scaled to -1 to 1 both ways. `None` past
/// [`MAX_POINTS`].
fn edges(path: &BezPath, b: kurbo::Rect) -> Option<Vec<(Point, Point)>> {
    let mut out: Vec<(Point, Point)> = vec![];
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    let place = |p: Point| Point::new((p.x - b.x0) / b.width() * 2.0 - 1.0, (p.y - b.y0) / b.height() * 2.0 - 1.0);
    kurbo::flatten(path, b.width().max(b.height()) * 5e-4, |el| {
        let to = match el {
            PathEl::MoveTo(p) => {
                // An open contour is filled as if it were closed.
                out.push((last, start));
                (start, last) = (place(p), place(p));
                return;
            }
            PathEl::LineTo(p) => place(p),
            _ => start,
        };
        if out.len() <= MAX_POINTS {
            out.push((last, to));
        }
        last = to;
    });
    out.push((last, start));
    (out.len() <= MAX_POINTS).then_some(out)
}

/// The Legendre moments, across then down, of the area `edges` fill in a box from -1 to 1 both ways,
/// read along [`ROWS`] lines.
fn moments(edges: &[(Point, Point)], nonzero: bool) -> [[f64; ORDER + 1]; ORDER + 1] {
    let mut out = [[0.0; ORDER + 1]; ORDER + 1];
    let mut crossings: Vec<(f64, i32)> = vec![];
    for row in 0..ROWS {
        let y = (row as f64 + 0.5) / ROWS as f64 * 2.0 - 1.0;
        crossings.clear();
        for (a, c) in edges {
            let turn = match (a.y <= y, c.y <= y) {
                (true, false) => 1,
                (false, true) => -1,
                _ => continue,
            };
            crossings.push(((a.x + (y - a.y) / (c.y - a.y) * (c.x - a.x)).clamp(-1.0, 1.0), turn));
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut wind, down) = (0, legendre(y));
        for pair in crossings.windows(2) {
            let [(x0, turn), (x1, _)] = pair else { continue };
            wind += turn;
            if wind == 0 || !nonzero && wind % 2 == 0 {
                continue;
            }
            let (from, to) = (integral(*x0), integral(*x1));
            for (i, across) in out.iter_mut().enumerate() {
                for (j, m) in across.iter_mut().enumerate().take(ORDER + 1 - i) {
                    *m += (to[i] - from[i]) * down[j];
                }
            }
        }
    }
    out
}

impl LetterShape {
    /// Measures `path`, y down, filled by the nonzero rule or else the even-odd rule. `None` for a
    /// shape with no area, invalid geometry, or an outline past the measurement limits.
    pub fn of(path: &BezPath, nonzero: bool) -> Option<Self> {
        Self::of_with_limit(path, nonzero).0
    }

    /// Measures as in [`Self::of`] and reports whether an element or flattened point limit was hit.
    pub fn of_with_limit(path: &BezPath, nonzero: bool) -> (Option<Self>, bool) {
        if path.elements().len() > MAX_ELEMENTS {
            return (None, true);
        }
        if !path.is_finite() {
            return (None, false);
        }
        let b = path.bounding_box();
        let ratio = b.width() / b.height();
        if !(ratio.is_finite() && ratio > 0.0 && b.width().is_finite()) {
            return (None, false);
        }
        let Some(edges) = edges(path, b) else { return (None, true) };
        let moments = moments(&edges, nonzero);
        // Less is the rounding of lines drawn there and back.
        if moments[0][0] < 1e-6 {
            return (None, false);
        }
        let mut out = [0; VALUES];
        let mut set = |at: usize, v: f64| {
            let steps = if coarse(at) { 127.0 } else { 254.0 };
            if let Some(o) = out.get_mut(at) {
                *o = (v * steps).round().clamp(-127.0, 127.0) as i8;
            }
        };
        let mut at = 0;
        for order in 0..=ORDER {
            for (i, across) in moments.iter().enumerate().take(order + 1) {
                let j = order - i;
                // Each moment is weighted so that the distance of two shapes is that of their
                // pictures, smoothed.
                let weight = ((2 * i + 1) as f64 * (2 * j + 1) as f64).sqrt();
                set(at, across[j] * weight / (2.0 * ROWS as f64));
                at += 1;
            }
        }
        set(at, ratio.ln() / 4.0);
        (Some(LetterShape(out)), false)
    }

    /// How far `other` is from this shape: 0 for shapes that look the same.
    pub fn distance(&self, other: &Self) -> f64 {
        distance(&self.0, &other.0)
    }
}

fn distance(a: &[i8; VALUES], b: &[i8; VALUES]) -> f64 {
    let sum: i32 = a
        .iter()
        .zip(b)
        .enumerate()
        .map(|(at, (a, b))| {
            let d = (i32::from(*a) - i32::from(*b)) * if coarse(at) { 2 } else { 1 };
            d * d
        })
        .sum();
    f64::from(sum).sqrt() / 254.0
}

/// A face of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapedFace {
    /// The ID of the font source that has it (`google/fonts`).
    pub source: String,
    pub family: String,
    pub style: String,
}

/// A family [`LetterShapes::similar`] lists, by its closest face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similar<'a> {
    pub face: &'a ShapedFace,
    /// The mean distance of the shapes from the face's nearest letters.
    pub distance: f64,
}

/// The letter shapes of many faces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LetterShapes {
    faces: Vec<ShapedFace>,
    /// [`LETTERS`] for each face, in the order of [`CHARS`].
    shapes: Vec<[i8; VALUES]>,
}

impl LetterShapes {
    /// Adds a face with the shape of each character of [`CHARS`], in order, or `None` where it has
    /// none. A face whose letters look as those of a face added before is left out: the shapes could
    /// not tell them apart. At equal distances, [`Self::similar`] lists the one added first
    /// → whether it was added.
    pub fn add(&mut self, face: ShapedFace, letters: &[Option<LetterShape>]) -> bool {
        let letters: Vec<[i8; VALUES]> = (0..LETTERS).map(|k| letters.get(k).copied().flatten().map_or([NONE; VALUES], |shape| shape.0)).collect();
        if self.faces.len() >= MAX_FACES || self.shapes.chunks(LETTERS).any(|other| same_letters(other, &letters)) {
            return false;
        }
        self.faces.push(face);
        self.shapes.extend(letters);
        true
    }

    /// How many faces it holds.
    pub fn len(&self) -> usize {
        self.faces.len()
    }

    /// Whether it holds no face.
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// The table as bytes: [`MAGIC`], the length of the names as a little-endian `u32`, the names
    /// (each face's source, family and style split by tabs, one face to a line), then the shapes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let names: String = self.faces.iter().map(|f| format!("{}\t{}\t{}\n", f.source, f.family, f.style)).collect();
        let mut out = MAGIC.to_vec();
        out.extend(u32::try_from(names.len()).unwrap_or(u32::MAX).to_le_bytes());
        out.extend(names.as_bytes());
        out.extend(self.shapes.iter().flatten().map(|v| v.to_le_bytes()[0]));
        out
    }

    /// The table [`Self::to_bytes`] wrote. `None` for bytes that are not one.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (len, rest) = bytes.strip_prefix(MAGIC)?.split_first_chunk::<4>()?;
        let (names, shapes) = rest.split_at_checked(usize::try_from(u32::from_le_bytes(*len)).ok()?)?;
        let faces = std::str::from_utf8(names)
            .ok()?
            .lines()
            .map(|line| {
                let mut parts = line.split('\t').map(str::to_string);
                let face = ShapedFace { source: parts.next()?, family: parts.next()?, style: parts.next()? };
                parts.next().is_none().then_some(face)
            })
            .collect::<Option<Vec<_>>>()?;
        if faces.len() > MAX_FACES || shapes.len() != faces.len() * LETTERS * VALUES {
            return None;
        }
        let shapes =
            shapes.chunks_exact(VALUES).filter_map(|c| <[u8; VALUES]>::try_from(c).ok().map(|c| c.map(|v| i8::from_le_bytes([v])))).collect();
        Some(LetterShapes { faces, shapes })
    }

    /// The families whose letters look most like `shapes`, the closest first, at most `count`, each
    /// by its closest face that `wanted` accepts. Each shape is compared with every letter of a
    /// face, since what it spells is not known. None within [`MAX_DISTANCE`], or fewer than
    /// [`MIN_SHAPES`] different shapes: none listed. The flag says whether any different shape was left out.
    /// A cancel stops it between faces.
    pub fn similar(&self, shapes: &[LetterShape], count: usize, wanted: &dyn Fn(&ShapedFace) -> bool) -> Result<(Vec<Similar<'_>>, bool), Cancelled> {
        let mut different: Vec<&LetterShape> = vec![];
        let mut truncated = false;
        for shape in shapes {
            if different.iter().any(|d| d.distance(shape) < SAME_LETTER) {
                continue;
            }
            if different.len() == MAX_SHAPES {
                truncated = true;
                break;
            }
            different.push(shape);
        }
        if different.len() < MIN_SHAPES {
            return Ok((vec![], truncated));
        }
        let most = MAX_DISTANCE * different.len() as f64;
        let mut near = vec![];
        for (face, letters) in self.faces.iter().zip(self.shapes.chunks(LETTERS)) {
            cancel::check()?;
            let mut sum = 0.0;
            for shape in &different {
                sum += letters.iter().filter(|l| l[0] != NONE).map(|l| distance(l, &shape.0)).fold(SHAPE_CAP, f64::min);
                if sum > most {
                    break;
                }
            }
            if sum <= most {
                near.push(Similar { face, distance: sum / different.len() as f64 });
            }
        }
        // Each family by its closest face, with ties in table order.
        near.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let mut families = std::collections::HashSet::new();
        near.retain(|s| {
            let family = s.face.family.to_ascii_lowercase();
            !families.contains(&family) && wanted(s.face) && families.insert(family)
        });
        near.truncate(count);
        Ok((near, truncated))
    }
}

/// Do two faces have the same characters, which look the same on average?
fn same_letters(a: &[[i8; VALUES]], b: &[[i8; VALUES]]) -> bool {
    let most = 2.0 * ALIKE * a.len() as f64;
    let mut sum = 0.0;
    a.iter().zip(b).all(|(a, b)| {
        sum += distance(a, b);
        (a[0] == NONE) == (b[0] == NONE) && sum <= most
    })
}

#[cfg(test)]
#[path = "letter_shapes_tests.rs"]
mod tests;
