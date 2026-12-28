//! Registration marks for print and cut: the printed marks a cutter's optical sensor finds before
//! it cuts, so that the cut lands on the print.
//!
//! A [`MarkSystem`] fixes the marks' shapes. [`Marks`] places them on a page, and reads them back
//! from where the marks lie in a document, so that moved marks move the registration with them.
//! All values are millimeters on the page, `x` right and `y` down from its top-left corner.

use std::ops::RangeInclusive;

use crate::{Camm, Error, Language};
mod paired;
#[cfg(test)]
mod paired_tests;
pub use paired::{FeedEdge, Paired};

/// The side of the filled square at the first mark, mm.
pub const SQUARE_MM: f64 = 5.0;
/// The diameter of the filled circles of the Roland GX systems, mm.
pub const CIRCLE_MM: f64 = 10.0;
/// The radius of the filled circles of the Roland GX systems, mm.
pub const CIRCLE_RADIUS_MM: f64 = CIRCLE_MM / 2.0;
/// The length of each arm of a corner mark, mm. The Silhouette encoder announces this length to
/// the machine (`TB51`), so the marks are drawn at it.
pub const ARM_MM: f64 = 20.0;
/// The stroke of a corner mark, mm: the line thickness the encoder announces (`TB53`).
pub const STROKE_MM: f64 = 0.5;
/// The margins taken between the page's edges and the marks, mm.
pub const MARGIN_MM: RangeInclusive<f64> = (STROKE_MM / 2.0)..=100.0;
/// The margin by default, mm.
pub const DEFAULT_MARGIN_MM: f64 = 10.0;
/// How far apart the marks must lie on each axis, mm: room for two arms that do not touch.
const MIN_SPAN_MM: f64 = 2.0 * ARM_MM + 1.0;
/// How far short of [`MIN_SPAN_MM`] a span may measure and still be taken, mm.
const SPAN_SLACK_MM: f64 = 1e-6;

/// A kind of registration marks a cutter can find.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkSystem {
    /// Three marks: a filled square at the top-left corner and corner marks at the top-right and
    /// bottom-left corners, their arms pointing inward. The machine searches for three marks.
    #[default]
    Silhouette,
    /// Corner marks at all four corners, arms pointing inward. The machine searches for four marks,
    /// which only some machines can.
    SilhouetteFour,
    /// Three filled 10 mm circles at the bottom-left, bottom-right and top-left corners, for the
    /// Roland GX-24.
    RolandThree,
    /// Four filled 10 mm circles, one at each corner, for the Roland GX-300 to GX-640.
    RolandFour,
    /// Printable paired squares; no cutter program searches for them.
    Paired,
}

impl MarkSystem {
    pub const ALL: [Self; 5] = [Self::Silhouette, Self::SilhouetteFour, Self::RolandThree, Self::RolandFour, Self::Paired];

    /// The `system` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Silhouette => "silhouette",
            Self::SilhouetteFour => "silhouette-4",
            Self::RolandThree => "roland-3",
            Self::Paired => "paired",
            Self::RolandFour => "roland-4",
        }
    }

    /// The system with id `s`, exactly.
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == s)
    }

    /// Default mark count; use the placed geometry for variable pairs.
    pub fn count(self) -> usize {
        match self {
            Self::Silhouette | Self::RolandThree => 3,
            Self::Paired => 2 * Paired::DEFAULT_PAIRS,
            Self::SilhouetteFour | Self::RolandFour => 4,
        }
    }

    /// Whether the marks are the filled circles of the Roland GX cutters.
    pub fn is_roland(self) -> bool {
        matches!(self, Self::RolandThree | Self::RolandFour)
    }

    /// Whether a program in `language` makes the machine search for these marks.
    pub fn searched_in(self, language: Language) -> bool {
        match self {
            Self::Silhouette | Self::SilhouetteFour => matches!(language, Language::Silhouette(_)),
            Self::RolandThree => language == Language::Camm(Camm::Gx24),
            Self::Paired => false,
            Self::RolandFour => language == Language::Camm(Camm::GxPro),
        }
    }

    /// The language a job with these marks uses when neither it nor its machine names one.
    pub fn default_language(self) -> Language {
        match self {
            Self::Silhouette | Self::SilhouetteFour => Language::Silhouette(crate::Generation::Cameo4),
            Self::RolandThree => Language::Camm(Camm::Gx24),
            Self::Paired => Language::Dmpl,
            Self::RolandFour => Language::Camm(Camm::GxPro),
        }
    }

    /// What the system needs, for an error naming a language that does not search for its marks.
    pub fn needs(self) -> &'static str {
        match self {
            Self::Silhouette | Self::SilhouetteFour => "a Silhouette language",
            Self::RolandThree => "CAMM-GL III for the Roland GX-24 (cammGx24)",
            Self::Paired => "external registration software (DMPL has no mark search)",
            Self::RolandFour => "CAMM-GL III for the Roland GX-300 to GX-640 (cammGxPro)",
        }
    }
}

/// One printed mark, page mm.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// A filled square `[x0, y0, x1, y1]`.
    Square([f64; 4]),
    /// Leading reference rectangle.
    Bar([f64; 4]),
    /// A stroked corner: the end of one arm, the corner, the end of the other arm.
    Corner([(f64, f64); 3]),
    /// A filled circle [`CIRCLE_MM`] across, by its center.
    Circle((f64, f64)),
}

impl Mark {
    /// The box of the mark's outline, before its stroke: `[x0, y0, x1, y1]`.
    pub fn bounds(&self) -> [f64; 4] {
        match self {
            Self::Square(r) | Self::Bar(r) => *r,
            Self::Circle((x, y)) => [x - CIRCLE_RADIUS_MM, y - CIRCLE_RADIUS_MM, x + CIRCLE_RADIUS_MM, y + CIRCLE_RADIUS_MM],
            Self::Corner(pts) => pts.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, &(x, y)| {
                [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
            }),
        }
    }
}

/// Registration marks on a page. Only [`Marks::on_page`] and the readers make them, and the
/// fields are read through methods, so the printed extent matches the marks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marks {
    system: MarkSystem,
    grid: Option<paired::Grid>,
    /// The point the cut is measured from: for the Silhouette systems the top-left corner of the
    /// first mark, for the Roland systems the bottom-left corner of the square around the
    /// bottom-left circle.
    origin_mm: (f64, f64),
    /// Silhouette: from the first mark's left edge to the corner of the top-right mark. Roland:
    /// between the centers of the bottom-left and bottom-right circles.
    width_mm: f64,
    /// Silhouette: from the first mark's top edge to the corner of the bottom-left mark. Roland:
    /// between the centers of the bottom-left and top-left circles.
    length_mm: f64,
    /// The printed extent of the marks as they lie, strokes included: `[x0, y0, x1, y1]`.
    printed_mm: [f64; 4],
}

impl Marks {
    /// The kind of marks.
    pub fn system(&self) -> MarkSystem {
        self.system
    }

    /// The point the cut is measured from, mm: for the Silhouette systems the top-left corner of
    /// the first mark, for the Roland systems the bottom-left corner of the square around the
    /// bottom-left circle.
    pub fn origin_mm(&self) -> (f64, f64) {
        self.origin_mm
    }

    /// Across the marks, mm: for the Silhouette systems from the first mark's left edge to the
    /// corner of the top-right mark, for the Roland systems between the bottom circles' centers.
    pub fn width_mm(&self) -> f64 {
        self.width_mm
    }

    /// Down the marks, mm: for the Silhouette systems from the first mark's top edge to the corner
    /// of the bottom-left mark, for the Roland systems between the left circles' centers.
    pub fn length_mm(&self) -> f64 {
        self.length_mm
    }

    /// The marks of `system` on a page `width_mm` by `length_mm`, `margin_mm` in from each edge
    /// (to a circle's edge for the Roland systems). An error when the margin is outside
    /// [`MARGIN_MM`] or leaves the marks too close together.
    pub fn on_page(system: MarkSystem, width_mm: f64, length_mm: f64, margin_mm: f64) -> Result<Self, Error> {
        if !MARGIN_MM.contains(&margin_mm) {
            return Err(Error::Invalid("the margin must be from 0.25 to 100 mm".into()));
        }
        if system == MarkSystem::Paired {
            let config = Paired { pairs: Some(Paired::DEFAULT_PAIRS), ..Paired::default() };
            let inset = margin_mm + config.size + config.clearance;
            return config.on_artwork([width_mm, length_mm], [inset, inset, width_mm - inset, length_mm - inset]);
        }
        let (origin_mm, inset) = if system.is_roland() {
            ((margin_mm, length_mm - margin_mm), 2.0 * margin_mm + CIRCLE_MM)
        } else {
            ((margin_mm, margin_mm), 2.0 * margin_mm)
        };
        let mut marks = Self { system, grid: None, origin_mm, width_mm: width_mm - inset, length_mm: length_mm - inset, printed_mm: [0.0; 4] };
        marks.printed_mm = printed(&marks.marks(), std::iter::repeat(STROKE_MM));
        marks.check().map_err(|_| {
            Error::Invalid(format!(
                "the page is too small for registration marks {margin_mm} mm in from its edges: they need {} mm between them on each side",
                MIN_SPAN_MM
            ))
        })?;
        Ok(marks)
    }

    /// [`Marks::from_marks`] for marks printed with the strokes `strokes_mm`, one width for each
    /// mark in `marks` (only corner strokes are read): the printed extent takes in those strokes rather
    /// than [`STROKE_MM`]. The registration is still measured from the marks' centerlines.
    pub fn from_stroked_marks(marks: &[Mark], strokes_mm: &[f64]) -> Result<Self, Error> {
        if strokes_mm.len() != marks.len() || !strokes_mm.iter().all(|w| w.is_finite() && *w >= 0.0) {
            return Err(Error::Invalid("each registration mark needs one finite stroke width".into()));
        }
        let mut read = Self::from_marks(marks)?;
        read.printed_mm = printed(marks, strokes_mm.iter().copied());
        Ok(read)
    }

    /// Read the marks' shapes and positions in page millimeters, in any order.
    pub fn from_marks(marks: &[Mark]) -> Result<Self, Error> {
        if marks.len() >= 4 && marks.iter().all(|m| matches!(m, Mark::Square(_) | Mark::Bar(_))) {
            return paired::read(marks);
        }
        let boxes: Vec<[f64; 4]> = marks.iter().map(Mark::bounds).collect();
        for mark in marks {
            match mark {
                Mark::Bar(_) => return Err(Error::Invalid("a leading bar needs paired squares".into())),
                Mark::Square(b) => {
                    if !b.iter().all(|v| v.is_finite()) || (b[2] - b[0] - SQUARE_MM).abs() > 0.01 || (b[3] - b[1] - SQUARE_MM).abs() > 0.01 {
                        return Err(Error::Invalid("a registration square must have 5 mm axis-aligned sides".into()));
                    }
                }
                Mark::Corner(pts) => {
                    if !pts.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
                        return Err(Error::Invalid("a registration corner has non-finite points".into()));
                    }
                }
                // Circles are read on their own; a mix of circles and other marks is refused there.
                Mark::Circle(_) => return Self::from_circles(marks),
            }
        }
        let nearest = boxes.iter().enumerate().min_by(|a, b| (a.1[0] + a.1[1]).total_cmp(&(b.1[0] + b.1[1]))).map_or(0, |(i, _)| i);
        let squares: Vec<usize> = marks.iter().enumerate().filter(|(_, m)| matches!(m, Mark::Square(_))).map(|(i, _)| i).collect();
        let system = match (marks.len(), squares.as_slice()) {
            (3, [i]) if *i == nearest => MarkSystem::Silhouette,
            (4, []) => MarkSystem::SilhouetteFour,
            (3 | 4, _) => {
                return Err(Error::Invalid(
                    "the registration marks do not match a mark system: three marks need a filled square at the top-left and two corners, four marks need four corners"
                        .into(),
                ));
            }
            (n, _) => return Err(Error::Invalid(format!("the registration marks layer holds {n} marks: it must hold 3 or 4"))),
        };
        let best = |key: fn(&[f64; 4]) -> f64| boxes.iter().enumerate().max_by(|a, b| key(a.1).total_cmp(&key(b.1))).map_or(0, |(i, _)| i);
        let right = best(|b| b[2] - b[1]);
        let below = best(|b| b[3] - b[0]);
        if nearest == right || nearest == below || right == below {
            return Err(Error::Invalid("the registration marks do not occupy separate corners".into()));
        }
        for (i, mark) in marks.iter().enumerate() {
            if let Mark::Corner(pts) = mark {
                let dx = if i == nearest || i == below { ARM_MM } else { -ARM_MM };
                let dy = if i == nearest || i == right { ARM_MM } else { -ARM_MM };
                let arm = |p: (f64, f64), x: f64, y: f64| (p.0 - pts[1].0 - x).abs() <= 0.01 && (p.1 - pts[1].1 - y).abs() <= 0.01;
                if !((arm(pts[0], dx, 0.0) && arm(pts[2], 0.0, dy)) || (arm(pts[2], dx, 0.0) && arm(pts[0], 0.0, dy))) {
                    return Err(Error::Invalid(
                        "a registration corner must have two axis-aligned 20 mm arms pointing inward and meeting at the middle point".into(),
                    ));
                }
            }
        }
        let first = boxes[nearest];
        let marks = Self {
            system,
            grid: None,
            origin_mm: (first[0], first[1]),
            width_mm: boxes[right][2] - first[0],
            length_mm: boxes[below][3] - first[1],
            printed_mm: printed(marks, std::iter::repeat(STROKE_MM)),
        };
        marks.check()?;
        // The machine searches for the other marks in line with the first: the top-right mark at
        // its top edge, the bottom-left at its left edge, a fourth at the corner they make.
        let (x1, y1) = (first[0] + marks.width_mm, first[1] + marks.length_mm);
        let mut expected = vec![(right, [x1 - ARM_MM, first[1], x1, first[1] + ARM_MM]), (below, [first[0], y1 - ARM_MM, first[0] + ARM_MM, y1])];
        if let Some(last) = (0..boxes.len()).find(|i| ![nearest, right, below].contains(i)) {
            expected.push((last, [x1 - ARM_MM, y1 - ARM_MM, x1, y1]));
        }
        if expected.iter().any(|(i, b)| boxes[*i].iter().zip(b).any(|(v, w)| (v - w).abs() > 0.01)) {
            return Err(Error::Invalid(
                "the registration marks are out of line: the top-right mark must be level with the first and the bottom-left mark under it".into(),
            ));
        }
        Ok(marks)
    }

    /// [`Marks::from_marks`] for the circles of the Roland systems: three at the bottom-left,
    /// bottom-right and top-left corners, or four, one at each corner.
    fn from_circles(marks: &[Mark]) -> Result<Self, Error> {
        let mut centers = Vec::with_capacity(marks.len());
        for mark in marks {
            match mark {
                Mark::Circle((x, y)) if x.is_finite() && y.is_finite() => centers.push((*x, *y)),
                Mark::Circle(_) => return Err(Error::Invalid("a registration circle has a non-finite center".into())),
                _ => return Err(Error::Invalid("the registration marks mix circles with other marks: use circles only, or none".into())),
            }
        }
        let system = match centers.len() {
            3 => MarkSystem::RolandThree,
            4 => MarkSystem::RolandFour,
            n => return Err(Error::Invalid(format!("the registration marks layer holds {n} marks: it must hold 3 or 4"))),
        };
        let pick = |key: fn(&(f64, f64)) -> f64| centers.iter().enumerate().max_by(|a, b| key(a.1).total_cmp(&key(b.1))).map_or(0, |(i, _)| i);
        // Page `y` runs down: the bottom-left circle lies farthest down and left, and so on.
        let bottom_left = pick(|&(x, y)| y - x);
        let bottom_right = pick(|&(x, y)| x + y);
        let top_left = pick(|&(x, y)| -x - y);
        if bottom_left == bottom_right || bottom_left == top_left || bottom_right == top_left {
            return Err(Error::Invalid("the registration marks do not occupy separate corners".into()));
        }
        let (bl, br, tl) = (centers[bottom_left], centers[bottom_right], centers[top_left]);
        let marks = Self {
            system,
            grid: None,
            origin_mm: (bl.0 - CIRCLE_RADIUS_MM, bl.1 + CIRCLE_RADIUS_MM),
            width_mm: br.0 - bl.0,
            length_mm: bl.1 - tl.1,
            printed_mm: printed(marks, std::iter::repeat(0.0)),
        };
        marks.check()?;
        // The machine searches for the other circles in line with the bottom-left one: the
        // bottom-right level with it, the top-left above it, a fourth at the corner they make.
        let mut expected = vec![(bottom_right, (bl.0 + marks.width_mm, bl.1)), (top_left, (bl.0, bl.1 - marks.length_mm))];
        if let Some(last) = (0..centers.len()).find(|i| ![bottom_left, bottom_right, top_left].contains(i)) {
            expected.push((last, (br.0, tl.1)));
        }
        if expected.iter().any(|&(i, (x, y))| (centers[i].0 - x).abs() > 0.01 || (centers[i].1 - y).abs() > 0.01) {
            return Err(Error::Invalid(
                "the registration circles are out of line: the bottom-right circle must be level with the bottom-left one and the top-left circle above it"
                    .into(),
            ));
        }
        Ok(marks)
    }

    fn check(&self) -> Result<(), Error> {
        let spans = [self.origin_mm.0, self.origin_mm.1, self.width_mm, self.length_mm];
        // Marks made at the smallest span and read back from document points can come back a
        // rounding error short of it.
        let least = MIN_SPAN_MM - SPAN_SLACK_MM;
        if spans.iter().all(|v| v.is_finite()) && self.width_mm >= least && self.length_mm >= least {
            Ok(())
        } else {
            Err(Error::Invalid(format!("the registration marks lie too close together: they need {MIN_SPAN_MM} mm between them on each side")))
        }
    }

    /// The printed marks, first the one at (Roland: next to) the origin.
    pub fn marks(&self) -> Vec<Mark> {
        let (x0, y0) = self.origin_mm;
        let (x1, y1) = (x0 + self.width_mm, y0 + self.length_mm);
        // A corner at (x, y) with arms running `dx` across and `dy` down.
        let corner = |x: f64, y: f64, dx: f64, dy: f64| Mark::Corner([(x + dx * ARM_MM, y), (x, y), (x, y + dy * ARM_MM)]);
        let mut out = vec![match self.system {
            MarkSystem::Paired => return self.grid.map_or_else(Vec::new, |g| g.draw(self)),
            MarkSystem::Silhouette => Mark::Square([x0, y0, x0 + SQUARE_MM, y0 + SQUARE_MM]),
            MarkSystem::SilhouetteFour => corner(x0, y0, 1.0, 1.0),
            MarkSystem::RolandThree | MarkSystem::RolandFour => return self.circles(),
        }];
        out.push(corner(x1, y0, -1.0, 1.0));
        out.push(corner(x0, y1, 1.0, -1.0));
        if self.system == MarkSystem::SilhouetteFour {
            out.push(corner(x1, y1, -1.0, -1.0));
        }
        out
    }

    /// The circles of the Roland systems: bottom-left, bottom-right, top-left, then a fourth at
    /// the top-right.
    fn circles(&self) -> Vec<Mark> {
        let (x0, y1) = (self.origin_mm.0 + CIRCLE_RADIUS_MM, self.origin_mm.1 - CIRCLE_RADIUS_MM);
        let (x1, y0) = (x0 + self.width_mm, y1 - self.length_mm);
        let mut out = vec![Mark::Circle((x0, y1)), Mark::Circle((x1, y1)), Mark::Circle((x0, y0))];
        if self.system == MarkSystem::RolandFour {
            out.push(Mark::Circle((x1, y0)));
        }
        out
    }

    /// The printed extent of the marks, including their strokes: `[x0, y0, x1, y1]`. Marks read
    /// with [`Marks::from_marks`] give the extent of the marks as they lie, which may differ from
    /// [`Marks::marks`] by the 0.01 mm each mark may lie out of line.
    pub fn extent(&self) -> [f64; 4] {
        self.printed_mm
    }
}

/// The printed extent of `marks`, the corners' strokes `strokes_mm` wide included:
/// `[x0, y0, x1, y1]`.
fn printed(marks: &[Mark], strokes_mm: impl Iterator<Item = f64>) -> [f64; 4] {
    marks.iter().zip(strokes_mm).fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, (mark, stroke)| {
        let [x0, y0, x1, y1] = mark.bounds();
        let grow = if matches!(mark, Mark::Corner(_)) { stroke / 2.0 } else { 0.0 };
        [b[0].min(x0 - grow), b[1].min(y0 - grow), b[2].max(x1 + grow), b[3].max(y1 + grow)]
    })
}

impl Marks {
    /// The box the art to cut must lie in: between the marks (for the Roland systems, between the
    /// circles' centers), `[x0, y0, x1, y1]`.
    pub fn inside(&self) -> [f64; 4] {
        if self.system.is_roland() {
            let (x0, y1) = (self.origin_mm.0 + CIRCLE_RADIUS_MM, self.origin_mm.1 - CIRCLE_RADIUS_MM);
            return [x0, y1 - self.length_mm, x0 + self.width_mm, y1];
        }
        let (x0, y0) = self.origin_mm;
        let pad = self.grid.map_or(0.0, |g| g.size);
        [x0 + pad, y0 + pad, x0 + self.width_mm - pad, y0 + self.length_mm - pad]
    }

    /// The registration craft-plotter encodes: an automatic search for the marks.
    pub fn registration(&self) -> craft_plotter::Registration {
        craft_plotter::Registration {
            width_mm: self.width_mm,
            length_mm: self.length_mm,
            origin_right_mm: self.origin_mm.0,
            origin_down_mm: self.origin_mm.1,
            search: true,
            quad: self.system == MarkSystem::SilhouetteFour,
        }
    }
}
