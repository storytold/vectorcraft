//! A fill with a freeform gradient
//! (<https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/gradients-overview.html>):
//! the `SmoothShadingStyle` entry of a `(Smooth Shading Style Filter)`. The form isn't publicly
//! documented; these are VectorCraft's own reader rules, learned from saved files:
//!
//! ```text
//! /SmoothShadingStyle : (name) points /ColorPoints ,
//! 0 O
//! c m y k r g b Xa                         the point's color, as a fill's style writes it
//! on opacity spread x y
//! /ColorPoint ,
//! …
//! curves /ColorCurves ,
//! closed points /ColorSegments ,
//! c m y k r g b Xa
//! opacity corner in.x in.y out.x out.y x y
//! /ColorSegment ,
//! …
//! /ColorCurve ,
//! …
//! method /InterpolationType ,              0: classic, as without the line
//! ;
//!  (SmoothShadingStyle) ,
//! ```
//!
//! A color that is the fill color the section wrote last, in this entry or before it, is left out.
//! A point that isn't `on` paints nothing. Opacity and spread are fractions, 0 to 1. A place is a
//! fraction of the object's box without its strokes, from its top left; the box is turned as the
//! object was (its `BBAccumRotation`), and a spread is read as a part of half that box's longer side.
//! A curve through one point is that point.
//!
//! VectorCraft draws its own smooth curve through a line's points, so the handles (`in`, `out`) and
//! the corner flag aren't kept.

use craft_geom::PathData;
use kurbo::{Affine, Point, Shape};
use vectorcraft_color::freeform::{Freeform, FreeformMode, FreeformPoint, spread_scale};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, Paint};

use super::super::lex::{Lexer, Tok};
use super::super::obj::{self, Names, V};
use super::super::paint;

/// Most color points read in one gradient, those on its lines included: VectorCraft's own limit. A
/// gradient with more keeps the drawn look.
pub(super) const MAX_POINTS: usize = 256;

/// How many times the box's side a point may lie from its top left: VectorCraft's own limit. A
/// gradient with a point farther away keeps the drawn look.
const MAX_REACH: f64 = 1000.0;

/// Most operands kept for one line of the entry.
const MAX_OPERANDS: usize = 32;

/// A freeform gradient as an art style holds it: its points are fractions of the object's box, from
/// its top left ([`Self::placed`]).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::import::ai) struct FreeformFill {
    pub(super) gradient: Freeform,
}

impl FreeformFill {
    /// The gradient on an object of outline `outline` (y down, as the reader leaves objects), turned
    /// by `turn` (radians, counterclockwise as seen). `None` when the outline has no box, the
    /// numbers don't make a place, or a spread is larger than the paint has on the outline's
    /// upright box.
    pub fn placed(&self, outline: &PathData, turn: f64) -> Option<Paint> {
        if outline.subpaths.is_empty() || !turn.is_finite() {
            return None;
        }
        let outline = outline.to_bezpath();
        let own = (Affine::rotate(turn) * &outline).bounding_box();
        let from_box = Affine::rotate(-turn) * Affine::new([own.width(), 0.0, 0.0, own.height(), own.x0, own.y0]);
        let mut gradient = self.gradient.clone();
        gradient.transform(from_box);
        if !gradient.points.iter().all(|p| p.at.is_finite()) {
            return None;
        }
        // The paint measures spreads on the outline's upright box: the same discs, where it has them.
        let upright = outline.bounding_box();
        let wider = spread_scale(own) / spread_scale(upright);
        if wider.is_finite() {
            for p in &mut gradient.points {
                let spread = f64::from(p.spread) * wider;
                // The slack is for rounding.
                if spread > 1.0 + 1e-4 {
                    return None;
                }
                p.spread = spread.min(1.0) as f32;
            }
        }
        let mut paint = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        paint.set_freeform(gradient);
        paint.pin(upright);
        Some(Paint::Gradient(Box::new(paint)))
    }
}

/// A curve being read.
struct Curve {
    closed: bool,
    /// How many of its points are still to come.
    left: usize,
    /// The index of its first point.
    first: usize,
}

/// The entry being read: the gradient so far, and how many points and curves are still to come
/// (`None` before the line that counts them).
#[derive(Default)]
struct Entry {
    gradient: Freeform,
    points: Option<usize>,
    curves: Option<usize>,
    curve: Option<Curve>,
}

/// Reads the entry whose `/SmoothShadingStyle` `lex` has just read, up to its `;`, its colors' names
/// read by `names`. `color` is the fill color in force, updated by the entry's colors; `named` takes
/// the named colors it uses. `Err` for an entry this doesn't read: `lex` is then left after what was
/// read, before a name that isn't the entry's.
pub(super) fn read(lex: &mut Lexer, names: &mut Names, color: &mut Option<Color>, named: &mut Vec<paint::Named>) -> Result<FreeformFill, ()> {
    let mut entry = Entry::default();
    let mut vals: Vec<V> = vec![];
    loop {
        let at = lex.offset();
        let Some(t) = lex.next_token() else { return Err(()) };
        match t.tok {
            Tok::Num(v) => vals.push(V::Num(v)),
            Tok::Str(s) | Tok::Hex(s) => vals.push(V::Str(s)),
            Tok::Name(n @ (b"All" | b"[Registration]" | b"Registration")) => vals.push(V::Name(obj::text(n))),
            Tok::Name(n) => {
                if entry.line(n, &vals, *color).is_none() {
                    lex.seek(at);
                    return Err(());
                }
                vals.clear();
            }
            Tok::Word(b";") => return entry.finish(),
            Tok::Word(b":") => {}
            // The end of a line, and overprint, which a fill's style isn't read with either.
            Tok::Word(b"," | b"O") => vals.clear(),
            Tok::Word(w) => {
                let op = std::str::from_utf8(w).unwrap_or_default();
                if !super::is_fill_color(op) {
                    return Err(());
                }
                let read = paint::color_op_in(op, &vals, names);
                *color = read.as_ref().and_then(|(p, _)| p.color());
                named.extend(read.and_then(|(_, n)| n));
                vals.clear();
            }
            Tok::Comment(_) | Tok::Data(_) | Tok::Preview(_) | Tok::Document(_) => {}
        }
        if vals.len() > MAX_OPERANDS {
            return Err(());
        }
    }
}

impl Entry {
    /// The line `vals /name ,`, `color` being the fill color in force: `None` when it isn't the
    /// entry's next line or its numbers aren't the line's.
    fn line(&mut self, name: &[u8], vals: &[V], color: Option<Color>) -> Option<()> {
        let nums: Vec<f64> = vals.iter().filter_map(V::num).collect();
        match name {
            b"ColorPoints" if self.points.is_none() => self.points = Some(count(*nums.last()?)?),
            b"ColorPoint" if self.curves.is_none() => {
                take_one(&mut self.points)?;
                let [on, opacity, spread, x, y] = nums.as_slice() else { return None };
                if flag(*on)? {
                    self.add(color?, *opacity, *spread, *x, *y)?;
                }
            }
            b"ColorCurves" if self.points == Some(0) && self.curves.is_none() => self.curves = Some(count(*nums.last()?)?),
            b"ColorSegments" if self.curve.is_none() => {
                take_one(&mut self.curves)?;
                let [closed, points] = nums.as_slice() else { return None };
                self.curve = Some(Curve { closed: flag(*closed)?, left: count(*points)?, first: self.gradient.points.len() });
            }
            b"ColorSegment" => {
                let curve = self.curve.as_mut()?;
                curve.left = curve.left.checked_sub(1)?;
                let [opacity, _corner, _in_x, _in_y, _out_x, _out_y, x, y] = nums.as_slice() else { return None };
                self.add(color?, *opacity, 0.0, *x, *y)?;
            }
            b"ColorCurve" => {
                let curve = self.curve.take().filter(|c| c.left == 0)?;
                let mut line: Vec<usize> = (curve.first..self.gradient.points.len()).collect();
                if line.len() >= 2 {
                    line.extend(curve.closed.then_some(curve.first));
                    self.gradient.lines.push(line);
                    self.gradient.mode = FreeformMode::Lines;
                }
            }
            // Another method mixes the colors in a way VectorCraft's freeform gradients don't.
            b"InterpolationType" if self.curves == Some(0) && self.curve.is_none() && nums == [0.0] => {}
            _ => return None,
        }
        Some(())
    }

    /// Adds a point: `None` when it is past [`MAX_POINTS`] or [`MAX_REACH`], or its opacity or
    /// spread isn't a fraction.
    fn add(&mut self, color: Color, opacity: f64, spread: f64, x: f64, y: f64) -> Option<()> {
        let part = |v: f64| (0.0..=1.0).contains(&v).then_some(v as f32);
        let near = |v: f64| v.abs() <= MAX_REACH;
        if self.gradient.points.len() >= MAX_POINTS || !near(x) || !near(y) {
            return None;
        }
        self.gradient.points.push(FreeformPoint { at: Point::new(x, y), color, opacity: part(opacity)?, spread: part(spread)?, selection_tag: 0 });
        Some(())
    }

    /// The gradient, once every point and curve counted has been read and at least one paints.
    fn finish(self) -> Result<FreeformFill, ()> {
        let whole = self.points == Some(0) && self.curves == Some(0) && self.curve.is_none();
        if whole && !self.gradient.points.is_empty() { Ok(FreeformFill { gradient: self.gradient }) } else { Err(()) }
    }
}

/// A count of points or curves: a whole number up to [`MAX_POINTS`].
fn count(v: f64) -> Option<usize> {
    (v.fract() == 0.0 && (0.0..=MAX_POINTS as f64).contains(&v)).then_some(v as usize)
}

/// A flag: 0 or 1.
fn flag(v: f64) -> Option<bool> {
    (v == 0.0 || v == 1.0).then_some(v == 1.0)
}

/// Counts down `left`: `None` when nothing is left or it isn't known yet.
fn take_one(left: &mut Option<usize>) -> Option<()> {
    *left = Some((*left)?.checked_sub(1)?);
    Some(())
}
