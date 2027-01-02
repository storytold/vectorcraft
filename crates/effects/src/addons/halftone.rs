//! Vector Halftone (Color Effects): the art as vector dots, lines or shapes sized by its tone, as a
//! live effect (Effect › Color Effects › Vector Halftone…, [`HALFTONE`]) and for Object › Vector
//! Halftone, which builds its paths with the same screens ([`Halftone::layers`]).
//!
//! The art is sampled from pixels ([`Samples`], drawn by the renderer) once per halftone cell on a
//! grid turned by the screen angle. AM sizes each cell's shape by its tone; Hybrid keeps the
//! smallest dots and holes in a share of cells and corners; Scattered has no grid: its round dots
//! sit at irregular positions and run together into blobs ([`Screening`]). Mono
//! screens follow lightness in one colour (or, with `fromArt`, each dot takes the art's colour under
//! it); CMYK screens follow the art's ink amounts (as CMYK output separates it), one screen per ink at
//! the classic angles or each ink's own ([`INKS`]), multiplied over each other; an ink can be
//! hidden. The dots can be clipped to the art's outline as real geometry.
//!
//! The renderer, the exporters ([`crate::bake_document`]) and Expand Appearance draw an object with
//! the effect as [`halftone_art`]: the renderer samples the art, so it registers how ([`set_art`]).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use craft_geom::kurbo::PathEl;
use craft_geom::{Affine, BezPath, CubicBez, FillRule, PathData, Point, Rect, shapes};
use craft_pathops::{self as po, BoolOp};
use serde_json::{Value, json};
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};
use vectorcraft_three_d::{spend_geometry_work, whole_geometry_work};

use crate::catalog::{EffectInfo, Lengths};
use crate::util::{flag, num, text};

mod outline;
mod scattered;
mod seams;
mod strokes;

use outline::Boundary;
pub use outline::{BrushPieces, art_outline, holds_area, inline_outward_contour};
pub use strokes::{Rules, Unstroked, draws_whole, paint_bounds, without_white_strokes};

/// Vector Halftone, the live effect.
pub const HALFTONE: &str = "addon.color.halftone";

/// Most halftone cells per screen.
pub const MAX_CELLS: f64 = 100_000.0;
/// Most pixels the tone is sampled from.
pub const MAX_SAMPLE_PIXELS: f64 = 16.0e6;
/// The steps of 3D geometry one cell of a screen counts as: its dot shaped, cut and joined to the
/// dots beside it.
const CELL_WORK: f64 = 256.0;
/// Sampling stays below the renderer's 32,768-pixel side limit, with room for rounding.
const MAX_SAMPLE_SIDE: f64 = 32_766.0;
/// AM omits cell tones below this, though shared corners can still contribute ink, and closes the
/// light holes smaller than this. Hybrid snaps both before this cutoff.
const MIN_TONE: f64 = 0.01;
/// Levels per channel the art's colours are rounded to with `fromArt` (one path per colour).
const COLOR_LEVELS: f64 = 15.0;
/// The mask of all nine samples of a cell ([`Samples::masked_points`]).
const ALL_SAMPLES: u16 = 0x1FF;
/// The `minDot` values hybrid screening takes, in percent of the cell.
pub const MIN_DOT_RANGE: std::ops::RangeInclusive<f64> = 1.0..=20.0;
/// The `minDot` hybrid screening uses when none is given, in percent of the cell.
pub const MIN_DOT_DEFAULT: f64 = 10.0;
/// The `spread` values scattered screening takes, in percent.
pub const SPREAD_RANGE: std::ops::RangeInclusive<f64> = 0.0..=100.0;
/// The `spread` scattered screening uses when none is given, in percent.
pub const SPREAD_DEFAULT: f64 = 50.0;
/// The largest `seed` scattered screening takes.
pub const MAX_SEED: u64 = 999_999;

/// How a screen turns tones into dots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screening {
    /// Dots are sized by their tones; cell tones below [`MIN_TONE`] are omitted.
    /// Shared corners can still contribute ink from the surrounding cells' tones. Cell and corner
    /// tones above 1 − [`MIN_TONE`] are full.
    Am,
    /// As [`Screening::Am`] between tones `min_dot` and 1 − `min_dot` (fractions of the cell).
    /// Lighter, a cell's dot is either `min_dot` or nothing; darker, a light hole on a cell
    /// corner is either `min_dot` or nothing. Which cells and corners get one follows a fixed
    /// threshold per grid point ([`hybrid_threshold`]), so the coverage over an area follows the
    /// tone.
    Hybrid { min_dot: f64 },
    /// Round dots at irregular positions, about one per cell area, that join into blobs as the tone
    /// rises ([`scattered`]). The dot shape and the screen angle are not read. `spread` (0..1) is how
    /// readily neighbors join, and `seed` picks the positions; each screen has its own.
    Scattered { spread: f64, seed: u64 },
}

/// What the screenings read besides the tones, as the parameters give them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreeningSettings {
    /// [`Screening::Hybrid`]'s smallest dot, in percent of the cell ([`MIN_DOT_RANGE`]).
    pub min_dot: f64,
    /// [`Screening::Scattered`]'s spread, in percent ([`SPREAD_RANGE`]).
    pub spread: f64,
    /// [`Screening::Scattered`]'s seed, up to [`MAX_SEED`].
    pub seed: u64,
}

impl Default for ScreeningSettings {
    fn default() -> Self {
        Self { min_dot: MIN_DOT_DEFAULT, spread: SPREAD_DEFAULT, seed: 0 }
    }
}

impl Screening {
    /// The ids [`Self::parse`] takes.
    pub const NAMES: [&str; 3] = ["am", "hybrid", "scattered"];

    /// The screening `name` names ([`Self::NAMES`], in any letter case) with those of `settings` it
    /// reads: `hybrid` the smallest dot, `scattered` the spread and the seed. `None` for an unknown
    /// name, or when a setting it reads is out of range.
    pub fn parse(name: &str, settings: ScreeningSettings) -> Option<Self> {
        let ScreeningSettings { min_dot, spread, seed } = settings;
        match name.to_ascii_lowercase().as_str() {
            "am" => Some(Screening::Am),
            "hybrid" => MIN_DOT_RANGE.contains(&min_dot).then_some(Screening::Hybrid { min_dot: min_dot / 100.0 }),
            "scattered" => (SPREAD_RANGE.contains(&spread) && seed <= MAX_SEED).then_some(Screening::Scattered { spread: spread / 100.0, seed }),
            _ => None,
        }
    }
}

/// The threshold (0..1) hybrid screening compares a tone with at grid point `i`, `j` of screen
/// `screen`: the R2 quasirandom lattice (fractional part of `i` / g + `j` / g², g the plastic
/// number), shifted by `offset` and by a quarter per screen. A share `p` of the grid points of
/// an area have a threshold below `p`, spread evenly without clumps or rows.
fn hybrid_threshold(i: i64, j: i64, screen: usize, offset: f64) -> f64 {
    const A1: f64 = 0.754_877_666_246_692_8;
    const A2: f64 = 0.569_840_290_998_053_3;
    (offset + i as f64 * A1 + j as f64 * A2 + screen as f64 * 0.25).rem_euclid(1.0)
}

/// The effect's catalogue entry.
pub(crate) fn catalog() -> Vec<EffectInfo> {
    vec![EffectInfo {
        id: HALFTONE,
        label: "Vector Halftone…",
        menu: &["Effect", "Color Effects"],
        params: "{shape: \"circle\"|\"ellipse\"|\"square\"|\"diamond\"|\"line\"|\"euclidean\"|\"elliptical\"|\"merging\" (circle; with AM screening from 1% up to full tone circle, ellipse and diamond dots stay inside their cell, sized to preserve the tone's coverage; below 1% these three shapes draw no dot; euclidean: round dots that become diamonds with rounded corners from 39% and meet corner to corner at 50%, then light holes, diamonds with rounded corners at first and round from 61%; elliptical: long dots that join into chains at 40% and on all sides at 60%, then long holes; merging: round dots that touch at the middle of each side at 78.5%, then merge along the sides toward each corner past touching (a little over 78.5%; a corner's tone is the mean of the surrounding cells, with clip only those that reach into the art, when any does), leaving curved holes on the corners that shrink to points; with AM at full tone every shape but line is the cell's square, for euclidean, elliptical and merging once the surrounding cells are at full tone too; euclidean, elliptical and merging dots of one color that share a cell side join into one outline without that side, and separate color paths stay separate), style: \"custom\"|\"grid\"|\"gridAngle\"|\"gridDots\"|\"gridDotsAngle\"|\"mergingDots\"|\"mergingDotsAngle\"|\"gridEllipses\"|\"gridEllipsesAngle\"|\"gridSquares\"|\"gridSquaresAngle\"|\"gridDiamonds\"|\"gridDiamondsAngle\"|\"gridLines\"|\"gridLinesAngle\"|\"gridChains\"|\"gridChainsAngle\" (custom; a named style sets the shape and angle over the stored ones: grid euclidean, gridDots circle, mergingDots merging, gridEllipses ellipse, gridSquares square, gridDiamonds diamond, gridLines line and gridChains elliptical, each at 0°, and the same name ending in Angle at 45°; effect.apply and effect.setParams refuse an unknown style), frequency: lines per inch 1..300 (20), angle: deg (45; CMYK: each ink's screen turns from it by that ink's own angle), mode: \"mono\"|\"cmyk\" (mono), cyanAngle: deg clockwise from angle (−30; CMYK), magentaAngle: deg clockwise from angle (30; CMYK), yellowAngle: deg clockwise from angle (−45; CMYK), blackAngle: deg clockwise from angle (0; CMYK), cyanVisible: bool (true; CMYK: false leaves out the cyan dots), magentaVisible: bool (true; CMYK: false leaves out the magenta dots), yellowVisible: bool (true; CMYK: false leaves out the yellow dots), blackVisible: bool (true; CMYK: false leaves out the black dots; effect.apply and effect.setParams require at least one visible ink with CMYK screens, and a stored CMYK effect with all four hidden draws all four; effect.setParams on it with one or more parameters, or with params {} and a visible that changes that effect's visibility, stores the inks the edit leaves out as shown, and with params {} and the effect's own visible, also in a call that changes another targeted effect's visibility, or params left out, leaves the stored inks as they are), color: mono dot colour (\"#000000\"), fromArt: bool (false; mono: each dot takes the art's colour under it), invert: bool (false; dots for light tones), clip: bool (true; the dots clipped to the art's outline, and the paper around the art does not lighten the dots on its edge; clipped or not, an opaque solid white stroke in Normal mode is not halftoned but stays a stroke, below or above the dots as it is in the art, and am closes light holes smaller than 1% of a cell), screening: \"am\"|\"hybrid\"|\"scattered\" (am: every cell's dot sized by its tone; hybrid: below minDot dots keep that size and fewer cells get one, and above 100 − minDot the light holes keep that size and fewer corners get one, so the coverage still follows the tone; circle, ellipse, diamond, euclidean, elliptical and merging only, square and line screen as am; scattered: round dots at irregular positions, about one per cell, that run together into blobs with round necks as the tone rises, the coverage over an area following the tone; shape, style and angle are not used, and each CMYK screen has its own positions; effect.apply and effect.setParams refuse an unknown screening), minDot: percent of the cell 1..20 (10; the smallest dot or hole hybrid screening draws), spread: percent 0..100 (50; how readily scattered dots run together, from dots that join only where they touch to heavy blobs), seed: whole number 0..999999 (0; picks the positions of scattered dots)} draws the object as vector halftone dots sized by its tone, as object.vectorHalftone makes them (CMYK screens multiply); the object is sampled as drawn with its other effects; at most 100000 cells per screen, past that the object draws as it is",
        defaults: json!({"shape": "circle", "style": "custom", "frequency": 20.0, "angle": 45.0, "mode": "mono", "cyanAngle": -30.0, "magentaAngle": 30.0, "yellowAngle": -45.0, "blackAngle": 0.0, "cyanVisible": true, "magentaVisible": true, "yellowVisible": true, "blackVisible": true, "color": "#000000", "fromArt": false, "invert": false, "clip": true, "screening": "am", "minDot": MIN_DOT_DEFAULT, "spread": SPREAD_DEFAULT, "seed": 0}),
        raster: false,
        lengths: Lengths::default(),
    }]
}

/// Does `n` carry a visible Vector Halftone effect?
pub fn has_halftone(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && e.id == HALFTONE)
}

/// The shape of a halftone dot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DotShape {
    Circle,
    Ellipse,
    Square,
    Diamond,
    Line,
    /// Round dots that become diamonds with rounded corners (from 39.3%), the corners sharpening
    /// until the dots meet corner to corner at 50% (a checkerboard), then light holes of the same
    /// shapes, diamonds with rounded corners at first and round from 60.7%.
    Euclidean,
    /// Elongated dots that join along their long side at 40% into chains, along their short side
    /// at 60%, then elongated holes.
    Elliptical,
    /// Round dots that touch their neighbors at the middle of each side at π / 4 (78.5%), then
    /// merge with them along the sides, leaving light holes with curved sides on the cell corners
    /// that shrink to points at full tone.
    Merging,
}

/// The named styles: each has an id, the label the Style list shows, a dot shape and a screen
/// angle. Every shape has a style at 0° and one at 45°.
pub const STYLES: [(&str, &str, DotShape, f64); 16] = [
    ("grid", "Grid", DotShape::Euclidean, 0.0),
    ("gridAngle", "Grid Angle", DotShape::Euclidean, 45.0),
    ("gridDots", "Grid Dots", DotShape::Circle, 0.0),
    ("gridDotsAngle", "Grid Dots Angle", DotShape::Circle, 45.0),
    ("mergingDots", "Merging Dots", DotShape::Merging, 0.0),
    ("mergingDotsAngle", "Merging Dots Angle", DotShape::Merging, 45.0),
    ("gridEllipses", "Grid Ellipses", DotShape::Ellipse, 0.0),
    ("gridEllipsesAngle", "Grid Ellipses Angle", DotShape::Ellipse, 45.0),
    ("gridSquares", "Grid Squares", DotShape::Square, 0.0),
    ("gridSquaresAngle", "Grid Squares Angle", DotShape::Square, 45.0),
    ("gridDiamonds", "Grid Diamonds", DotShape::Diamond, 0.0),
    ("gridDiamondsAngle", "Grid Diamonds Angle", DotShape::Diamond, 45.0),
    ("gridLines", "Grid Lines", DotShape::Line, 0.0),
    ("gridLinesAngle", "Grid Lines Angle", DotShape::Line, 45.0),
    ("gridChains", "Grid Chains", DotShape::Elliptical, 0.0),
    ("gridChainsAngle", "Grid Chains Angle", DotShape::Elliptical, 45.0),
];

/// The CMYK inks in the order of their channels: the id their parameters start with
/// (`cyanAngle`, `cyanVisible`, [`ink_keys`]), the label, and the default angle of the ink's
/// screen from the halftone's angle.
pub const INKS: [(&str, &str, f64); 4] =
    [("cyan", "Cyan", -30.0), ("magenta", "Magenta", 30.0), ("yellow", "Yellow", -45.0), ("black", "Black", 0.0)];

/// The parameter keys of ink `id` ([`INKS`]): its angle and whether it shows.
pub fn ink_keys(id: &str) -> (String, String) {
    (format!("{id}Angle"), format!("{id}Visible"))
}

/// One CMYK ink's own screen settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    /// Degrees from the halftone's angle.
    pub angle: f64,
    /// Whether the ink's dots are drawn.
    pub visible: bool,
}

impl Ink {
    /// The inks' defaults, in the order of [`INKS`]: their default angles, all shown.
    pub fn defaults() -> [Ink; 4] {
        INKS.map(|(_, _, angle)| Ink { angle, visible: true })
    }
}

/// The shape and angle of style `s`: `Some(None)` for `custom` (the shape and angle as given),
/// `None` for an unknown style.
pub fn style(s: &str) -> Option<Option<(DotShape, f64)>> {
    if s.eq_ignore_ascii_case("custom") {
        return Some(None);
    }
    STYLES.iter().find(|(name, ..)| name.eq_ignore_ascii_case(s)).map(|&(_, _, shape, angle)| Some((shape, angle)))
}

/// The style ids `style` accepts, `custom` first, joined by `sep`, for the messages that refuse an
/// unknown style.
pub fn style_ids(sep: &str) -> String {
    std::iter::once("custom").chain(STYLES.iter().map(|(id, ..)| *id)).collect::<Vec<_>>().join(sep)
}

impl DotShape {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "circle" | "round" | "dot" => DotShape::Circle,
            "ellipse" => DotShape::Ellipse,
            "square" => DotShape::Square,
            "diamond" => DotShape::Diamond,
            "line" | "lines" => DotShape::Line,
            "euclidean" => DotShape::Euclidean,
            "elliptical" => DotShape::Elliptical,
            "merging" => DotShape::Merging,
            _ => return None,
        })
    }

    /// The shape for tone `t` (0..1) in a cell of side `s` centred on the origin, the screen
    /// running along x, where the tone is the same all around the cell.
    #[cfg(test)]
    fn path(self, t: f64, s: f64) -> PathData {
        self.path_at(t, [t; 4], s)
    }

    /// The shape for tone `t` (0..1) in a cell of side `s` centred on the origin, the screen
    /// running along x, with `corners` the tones at the cell's corners (+x+y, −x+y, −x−y, +x−y).
    /// The Euclidean and Elliptical light holes past half tone, and the Merging ones past
    /// [`TOUCH`], sit on the cell corners, shared by the four cells around each, so each cell cuts
    /// its part of a hole by the corner's tone and the parts meet along the cell sides. The other
    /// shapes use `t` only.
    fn path_at(self, t: f64, corners: [f64; 4], s: f64) -> PathData {
        let square = |side: f64| shapes::rectangle(Rect::from_center_size(Point::ZERO, (side, side)));
        // A full-tone dot is the cell itself (with full-tone corners where holes sit on them);
        // Line keeps its overlap along the row.
        if t >= 1.0 && self != DotShape::Line && (!self.holes_on_corners() || corners.iter().all(|c| *c >= 1.0)) {
            return square(s);
        }
        match self {
            DotShape::Circle => cell_dot(t, s / 2.0, CellKind::Circle),
            DotShape::Ellipse => cell_dot(t, s / 2.0, CellKind::Ellipse),
            DotShape::Square => square(s * t.sqrt()),
            DotShape::Diamond => cell_dot(t, s / 2.0, CellKind::Diamond),
            // Cells along a row join into a line as thick as the tone.
            DotShape::Line => shapes::rectangle(Rect::from_center_size(Point::ZERO, (s * 1.001, s * t))),
            DotShape::Euclidean => PathData::from_bezpath(&spot(t, corners, s / 2.0, SpotKind::Euclidean)),
            DotShape::Elliptical => PathData::from_bezpath(&spot(t, corners, s / 2.0, SpotKind::Elliptical)),
            DotShape::Merging => PathData::from_bezpath(&merging(t, corners, s / 2.0)),
        }
    }

    /// Whether the shape's light holes sit on the cell corners ([`Self::path_at`]).
    fn holes_on_corners(self) -> bool {
        matches!(self, DotShape::Euclidean | DotShape::Elliptical | DotShape::Merging)
    }

    /// Whether a cell darkens its part of the corner, around the corner's hole
    /// ([`Self::path_at`]); only shapes whose holes sit on the corners use it.
    fn corner_has_ink(self, tone: f64) -> bool {
        if self == DotShape::Merging { merging_radius(tone) > 1.0 } else { tone - 0.5 >= HALF_TONE }
    }

    /// Whether [`Screening::Hybrid`] applies to the shape. Square and Line screen as
    /// [`Screening::Am`]: the light between square dots is a grid of lines, and lines have no dots.
    fn takes_hybrid(self) -> bool {
        !matches!(self, DotShape::Square | DotShape::Line)
    }

    /// The clipped dot the shape draws ([`CellKind`]), for the shapes whose dark tones leave light
    /// on the cell's own corners.
    fn cell_kind(self) -> Option<CellKind> {
        match self {
            DotShape::Circle => Some(CellKind::Circle),
            DotShape::Ellipse => Some(CellKind::Ellipse),
            DotShape::Diamond => Some(CellKind::Diamond),
            _ => None,
        }
    }
}

/// The grid point of each cell corner (+x+y, −x+y, −x−y, +x−y), as steps from the cell's own.
const CORNER_STEPS: [(i64, i64); 4] = [(1, 1), (0, 1), (0, 0), (1, 0)];

/// A cell's dot under [`Screening::Hybrid`] with smallest dot `min` (a fraction of the cell),
/// from the cell's tone `t` and its corners' tones `corners` (+x+y, −x+y, −x−y, +x−y) as
/// [`screen_dots`] reads them, at cell `i`, `j` of screen `screen`.
///
/// A tone above 0 and below `min` becomes `min` or 0, below [`MIN_TONE`] too, so the lightest
/// tones keep their share of dots. A corner tone past 1 − `min` and below
/// 1 becomes 1 − `min` (a hole of `min`) or 1 (no hole), decided once per grid point, so the
/// cells around a corner agree. Shapes with holes on the corners take the new corner tones. A
/// [`DotShape::cell_kind`] cell darker than 1 − `min`, or with a corner darker than that, is
/// drawn by quarters instead ([`HybridCell::Quarters`]): each quarter takes its corner's new tone
/// where the corner is darker than 1 − `min`, else the cell's original tone, so every
/// cell around a snapped corner draws the same part of its hole.
fn hybrid_tones(shape: DotShape, t: f64, corners: [f64; 4], min: f64, (i, j): (i64, i64), screen: usize) -> HybridCell {
    let light = 1.0 - min;
    let snap = |k: usize, c: f64| {
        if c <= light || c >= 1.0 {
            return c;
        }
        let (di, dj) = CORNER_STEPS[k];
        if hybrid_threshold(i + di, j + dj, screen, 0.5) < (1.0 - c) / min { light } else { 1.0 }
    };
    if let Some(kind) = shape.cell_kind()
        && (t > light || corners.iter().any(|c| *c > light))
    {
        return HybridCell::Quarters(kind, std::array::from_fn(|k| if corners[k] > light { snap(k, corners[k]) } else { t }));
    }
    let t = if t > 0.0 && t < min { if hybrid_threshold(i, j, screen, 0.0) < t / min { min } else { 0.0 } } else { t };
    let corners = if shape.holes_on_corners() { std::array::from_fn(|k| snap(k, corners[k])) } else { corners };
    HybridCell::Dot(t, corners)
}

/// A cell as [`hybrid_tones`] sets it.
enum HybridCell {
    /// The cell's tone and its corners' tones, drawn as [`DotShape::path_at`] draws them.
    Dot(f64, [f64; 4]),
    /// The tone of each quarter of a `kind` dot (+x+y, −x+y, −x−y, +x−y), drawn as
    /// [`quartered_dot`] draws them.
    Quarters(CellKind, [f64; 4]),
}

/// The `kind` dot in a cell of side `s` centered on the origin whose quarters (+x+y, −x+y,
/// −x−y, +x−y) cover the tones `tones`, each quarter clipped to the cell; the cell's square
/// when every tone is full.
fn quartered_dot(kind: CellKind, tones: [f64; 4], s: f64) -> PathData {
    if tones.iter().all(|u| *u >= 1.0) {
        return shapes::rectangle(Rect::from_center_size(Point::ZERO, (s, s)));
    }
    let h = s / 2.0;
    let quarters = std::array::from_fn(|k| corner_quarter(k, &kind.quadrant(cell_size(tones[k], kind)), h));
    PathData::from_bezpath(&around(quarters))
}

/// `curves` of the first quadrant (from the x axis to the y axis, in a quadrant of half side 1)
/// mapped to quadrant `k` (+x+y, −x+y, −x−y, +x−y) of a cell of half side `h`, counterclockwise.
fn corner_quarter(k: usize, curves: &[CubicBez], h: f64) -> Vec<CubicBez> {
    match k {
        0 => mapped(curves, |p| Point::new(p.x * h, p.y * h)),
        1 => reversed(&mapped(curves, |p| Point::new(-p.x * h, p.y * h))),
        2 => mapped(curves, |p| Point::new(-p.x * h, -p.y * h)),
        _ => reversed(&mapped(curves, |p| Point::new(p.x * h, -p.y * h))),
    }
}

/// The tone at which a Merging dot, a circle, reaches the middle of each side of its cell: π / 4.
const TOUCH: f64 = std::f64::consts::FRAC_PI_4;

/// The radius, in half cells, of the Merging circle for tone `u` (0..1): the circle of that area
/// up to [`TOUCH`] (radius 1), then the circle whose part inside the cell covers it (as
/// [`CellKind::Circle`] sizes it), up to the cell's corner (radius √2) at full tone. The
/// interpolated size can stay clamped to 1 just past touching; a corner has ink only above 1.
fn merging_radius(u: f64) -> f64 {
    if u <= TOUCH { (u.max(0.0) / TOUCH).sqrt() } else { cell_size(u, CellKind::Circle).clamp(1.0, std::f64::consts::SQRT_2) }
}

/// The Merging dot for tone `t` (0..1) in a cell of half side `h` centered on the origin, with
/// `corners` the tones at the cell's corners (+x+y, −x+y, −x−y, +x−y).
///
/// Up to [`TOUCH`] the dot is the circle of the tone's area. Past it the dark joins the
/// neighbors along the sides, and the light that is left are holes on the corners: each quarter of
/// the cell is the circle of its corner's tone clipped to the cell, so the cells around a corner
/// meet along their shared sides and draw one hole with curved sides between them, which shrinks to
/// the corner at full tone. A corner no darker than [`TOUCH`] leaves its quarter the circle that
/// just touches the sides. A cell lighter than [`TOUCH`] keeps its own circle, and still darkens
/// the part of each dark corner outside the circle that touches the sides.
fn merging(t: f64, corners: [f64; 4], h: f64) -> BezPath {
    use std::f64::consts::FRAC_PI_2;
    let unit_arc = || {
        let mut out = vec![];
        ellipse_arc(&mut out, 1.0, 1.0, 0.0, FRAC_PI_2);
        out
    };
    // The quarter of the clipped circle of a dark corner, from the x axis to the y axis.
    let neck = |c: f64| DotShape::Merging.corner_has_ink(c).then(|| merging_quadrant(merging_radius(c)));
    // Each corner's quarter as the first quadrant's curves map to it, kept counterclockwise.
    let quarter = |k: usize, curves: &[CubicBez]| -> Vec<CubicBez> {
        match k {
            0 => mapped(curves, |p| Point::new(p.x * h, p.y * h)),
            1 => reversed(&mapped(curves, |p| Point::new(-p.x * h, p.y * h))),
            2 => mapped(curves, |p| Point::new(-p.x * h, -p.y * h)),
            _ => reversed(&mapped(curves, |p| Point::new(p.x * h, -p.y * h))),
        }
    };
    if t >= TOUCH {
        let parts = corners.map(|c| neck(c).unwrap_or_else(unit_arc));
        return around(std::array::from_fn(|k| quarter(k, &parts[k])));
    }
    // The cell's own circle, apart from the dark of its corners.
    let r = merging_radius(t).min(1.0);
    let mut bp = BezPath::new();
    if r > 0.0 {
        let mut q1 = vec![];
        ellipse_arc(&mut q1, r, r, 0.0, FRAC_PI_2);
        bp.extend(four_quadrants(&mapped(&q1, |p| Point::new(p.x * h, p.y * h))));
    }
    for (k, c) in corners.into_iter().enumerate() {
        let Some(mut curves) = neck(c) else { continue };
        // The dark from the side out to the clipped circle, back along the circle that touches
        // the sides.
        curves.extend(reversed(&unit_arc()));
        let curves = quarter(k, &curves);
        let Some(first) = curves.first() else { continue };
        bp.move_to(first.p0);
        for c in &curves {
            bp.curve_to(c.p1, c.p2, c.p3);
        }
        bp.close_path();
    }
    bp
}

/// A scaled copy of the touching circle's cubic, clipped to the cell sides. Subdivision
/// preserves the common curve, so even a radius just above 1 stays outside the touching arc.
fn merging_quadrant(r: f64) -> Vec<CubicBez> {
    use craft_geom::kurbo::ParamCurve;
    let k = 4.0 / 3.0 * (std::f64::consts::FRAC_PI_2 / 4.0).tan();
    let curve = CubicBez::new((r, 0.0), (r, k * r), (k * r, r), (0.0, r));
    // Both coordinates are monotone. Find where x first reaches the cell's right side;
    // symmetry gives the crossing of its top side.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..50 {
        let mid = (lo + hi) / 2.0;
        if curve.eval(mid).x > 1.0 { lo = mid } else { hi = mid }
    }
    let t = (lo + hi) / 2.0;
    if t >= 0.5 {
        return vec![segment(Point::new(1.0, 0.0), Point::new(1.0, 1.0)), segment(Point::new(1.0, 1.0), Point::new(0.0, 1.0))];
    }
    let mut arc = curve.subsegment(t..1.0 - t);
    // Keep neighboring cells' endpoints exactly on their common sides.
    arc.p0.x = 1.0;
    arc.p3.y = 1.0;
    vec![segment(Point::new(1.0, 0.0), arc.p0), arc, segment(arc.p3, Point::new(0.0, 1.0))]
}

/// The Elliptical dot's height over its width: a dot as wide as its cell covers 40% of it
/// (π × ratio / 4 = 0.4 of a quadrant).
const ELLIPTICAL_RATIO: f64 = 1.6 / std::f64::consts::PI;

/// The Elliptical dot's middle-tone cut in a quadrant of half side 1, the line
/// `ELLIPTICAL_CUT.0 × x + y = ELLIPTICAL_CUT.1`. It meets the side x = 1 at y = 0.25 and the y
/// axis at 0.75 and runs through the quadrant's center, so the dot it cuts at 50% is its own
/// complement: the dark bridges across the x side from 40%, and the y side stays light until 60%.
const ELLIPTICAL_CUT: (f64, f64) = (0.5, 0.75);

/// Relative clearance from the cut line within which the cubic approximation can bulge past it.
const ELLIPTICAL_CUT_MARGIN: f64 = 1e-3;

/// Steps of the table of dot sizes per tone ([`dot_sizes`]) over tones 0..0.5.
const SIZE_STEPS: usize = 512;

static EUCLIDEAN: OnceLock<Vec<f64>> = OnceLock::new();
static ELLIPTICAL: OnceLock<Vec<f64>> = OnceLock::new();

/// The two spot-function dots.
#[derive(Clone, Copy)]
enum SpotKind {
    Euclidean,
    Elliptical,
}

impl SpotKind {
    /// The first quadrant of the dot of width `a` in a quadrant of half side 1.
    fn quadrant(self, a: f64) -> Vec<CubicBez> {
        match self {
            SpotKind::Euclidean => euclidean_quadrant(a),
            SpotKind::Elliptical => elliptical_quadrant(a),
        }
    }

    /// The width at which the dot covers half the cell.
    fn max_size(self) -> f64 {
        match self {
            SpotKind::Euclidean => 1.0,
            SpotKind::Elliptical => ELLIPTICAL_CUT.1 / ELLIPTICAL_RATIO,
        }
    }

    /// The y at `x` of the slanted edge of the half-tone dot's first quadrant (half side 1), the
    /// cut line. Larger dots up to half tone lie along part of it, and the line maps to itself
    /// when the quadrant is turned half round, so the light holes meet it the same way.
    fn cut_y(self, x: f64) -> f64 {
        match self {
            SpotKind::Euclidean => 1.0 - x,
            SpotKind::Elliptical => ELLIPTICAL_CUT.1 - ELLIPTICAL_CUT.0 * x,
        }
    }

    fn table(self) -> &'static OnceLock<Vec<f64>> {
        match self {
            SpotKind::Euclidean => &EUCLIDEAN,
            SpotKind::Elliptical => &ELLIPTICAL,
        }
    }
}

/// For tones `k / SIZE_STEPS × 0.5`, the width `a` of the dot of `kind` that covers that tone of the
/// cell [-1, 1]².
fn dot_sizes(kind: SpotKind) -> Vec<f64> {
    (0..=SIZE_STEPS)
        .map(|k| {
            // A quadrant of the cell has area 1.
            let target = k as f64 / SIZE_STEPS as f64 * 0.5;
            let (mut lo, mut hi) = (0.0, kind.max_size());
            for _ in 0..50 {
                let mid = (lo + hi) / 2.0;
                if curves_area(&kind.quadrant(mid)) < target { lo = mid } else { hi = mid }
            }
            (lo + hi) / 2.0
        })
        .collect()
}

/// The area between the origin and `curves`, which run from the x axis to the y axis.
fn curves_area(curves: &[CubicBez]) -> f64 {
    use craft_geom::kurbo::ParamCurveArea;
    curves.iter().map(|c| c.signed_area()).sum()
}

/// Cubic curves along the ellipse with semi-axes `a`, `b` from angle `t0` to `t1`, one for each
/// quarter turn or part of one.
fn ellipse_arc(out: &mut Vec<CubicBez>, a: f64, b: f64, t0: f64, t1: f64) {
    if t1 <= t0 {
        return;
    }
    let at = |th: f64| Point::new(a * th.cos(), b * th.sin());
    let n = ((t1 - t0) / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
    let d = (t1 - t0) / n;
    let k = 4.0 / 3.0 * (d / 4.0).tan();
    for i in 0..n as usize {
        let (u0, u1) = (t0 + d * i as f64, t0 + d * (i as f64 + 1.0));
        let (p0, p3) = (at(u0), at(u1));
        let c1 = p0 + k * craft_geom::Vec2::new(-a * u0.sin(), b * u0.cos());
        let c2 = p3 - k * craft_geom::Vec2::new(-a * u1.sin(), b * u1.cos());
        out.push(CubicBez::new(p0, c1, c2, p3));
    }
}

/// The straight segment from `p` to `q` as a cubic curve.
fn segment(p: Point, q: Point) -> CubicBez {
    CubicBez::new(p, p.lerp(q, 1.0 / 3.0), p.lerp(q, 2.0 / 3.0), q)
}

/// The first quadrant of the Elliptical dot of width `a` (height `ELLIPTICAL_RATIO × a`) in a
/// quadrant of half side 1, from the x axis to the y axis. Up to width 1 (40%) it follows the full
/// quarter ellipse. Wider dots are clipped at x = 1, forming a bridge to the next dot along x.
/// The arc splits at its closest point to [`ELLIPTICAL_CUT`] when it nearly touches the line, and
/// the line clips the ellipse when it crosses, keeping the dot off the y side.
fn elliptical_quadrant(a: f64) -> Vec<CubicBez> {
    use std::f64::consts::FRAC_PI_2;
    let b = a * ELLIPTICAL_RATIO;
    let mut out = vec![];
    if a <= 1.0 {
        ellipse_arc(&mut out, a, b, 0.0, FRAC_PI_2);
        return out;
    }
    let at = |th: f64| Point::new(a * th.cos(), b * th.sin());
    let (m, c) = ELLIPTICAL_CUT;
    // The ellipse crosses the side x = 1 at angle t0.
    let t0 = (1.0 / a).acos();
    let r = (m * a).hypot(b);
    if r <= c {
        out.push(segment(Point::new(1.0, 0.0), at(t0)));
        let start = if r > c * (1.0 - ELLIPTICAL_CUT_MARGIN) {
            // The adjoining cubic handles at phi are parallel to the cut line.
            let phi = b.atan2(m * a);
            ellipse_arc(&mut out, a, b, t0, phi);
            phi
        } else {
            t0
        };
        ellipse_arc(&mut out, a, b, start, FRAC_PI_2);
        return out;
    }
    // Between angles ts and te the ellipse lies beyond the cut line.
    let (phi, alpha) = (b.atan2(m * a), (c / r).acos());
    let (ts, te) = (phi - alpha, phi + alpha);
    let end = if te < FRAC_PI_2 { at(te) } else { Point::new(0.0, c) };
    out.push(segment(Point::new(1.0, 0.0), if t0 < ts || t0 >= te { at(t0) } else { Point::new(1.0, c - m) }));
    if t0 >= te {
        ellipse_arc(&mut out, a, b, t0, FRAC_PI_2);
        return out;
    }
    if t0 < ts {
        ellipse_arc(&mut out, a, b, t0, ts);
    }
    let from = out.last().map_or(Point::new(1.0, 0.0), |q| q.p3);
    out.push(segment(from, end));
    ellipse_arc(&mut out, a, b, te, FRAC_PI_2);
    out
}

/// The first quadrant of the Euclidean dot that reaches the axes at `s` (0..1) in a quadrant of
/// half side 1, from its point on the x axis to its point on the y axis, as cubic curves. Up to
/// 1 / √2 it is the circle of radius `s`. Larger, it is the square turned 45° whose side lies on the
/// diamond x + y = 1, with its corners rounded by arcs that meet the side at a tangent: the arcs'
/// radius shrinks from 1 / √2 (the circle) to 0 at `s` = 1, where the dot is the diamond. The dot
/// has no corner until it is the diamond, and its corners never reach past `s`.
fn euclidean_quadrant(s: f64) -> Vec<CubicBez> {
    use craft_geom::kurbo::ParamCurve;
    use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};
    let s = s.clamp(0.0, 1.0);
    // The quarter circle of radius 1 as one cubic; its middle lies on the circle at 45°, where
    // its direction is 45° too.
    let k = 4.0 / 3.0 * (SQRT_2 - 1.0);
    let unit = CubicBez::new(Point::new(1.0, 0.0), Point::new(1.0, k), Point::new(k, 1.0), Point::new(0.0, 1.0));
    if s <= FRAC_1_SQRT_2 {
        return mapped(&[unit], |p| Point::new(p.x * s, p.y * s));
    }
    // The rounding's radius `r` and its center (c, 0), the arc reaching the axis at c + r = s and
    // meeting the side x + y = 1 where its direction is 45°. The arcs are the halves of the
    // circle's cubic, so at 1 / √2 the dot is the circle above it, and its area does not jump.
    if s >= 1.0 {
        return vec![segment(Point::new(1.0, 0.0), Point::new(0.0, 1.0))];
    }
    let r = (1.0 - s) / (SQRT_2 - 1.0);
    let c = s - r;
    let half = unit.subsegment(0.0..0.5);
    let on_x = |p: Point| Point::new(c + r * p.x, r * p.y);
    let on_y = |p: Point| Point::new(r * p.y, c + r * p.x);
    let mut out = Vec::with_capacity(3);
    out.push(CubicBez::new(on_x(half.p0), on_x(half.p1), on_x(half.p2), on_x(half.p3)));
    // The side between the roundings, which has no length while the dot is the circle.
    let (from, to) = (Point::new(c + r * FRAC_1_SQRT_2, r * FRAC_1_SQRT_2), Point::new(r * FRAC_1_SQRT_2, c + r * FRAC_1_SQRT_2));
    if from.distance(to) > 1e-12 {
        out.push(segment(from, to));
    }
    // The rounding on the y axis is the mirror image of the one on the x axis, run backwards.
    out.push(CubicBez::new(on_y(half.p3), on_y(half.p2), on_y(half.p1), on_y(half.p0)));
    out
}

/// `curves` reversed, each curve run backwards.
fn reversed(curves: &[CubicBez]) -> Vec<CubicBez> {
    curves.iter().rev().map(|c| CubicBez::new(c.p3, c.p2, c.p1, c.p0)).collect()
}

/// `curves` with each point mapped by `f`.
fn mapped(curves: &[CubicBez], f: impl Fn(Point) -> Point) -> Vec<CubicBez> {
    curves.iter().map(|c| CubicBez::new(f(c.p0), f(c.p1), f(c.p2), f(c.p3))).collect()
}

/// The quadrant of the `kind` spot for tone `u` (0..0.5) in a cell of half side `h`, its size from
/// the kind's table ([`dot_sizes`]); for `u` of 0.5 and more, exactly the dot of
/// [`SpotKind::max_size`], which the table's last size can fall short of by a rounding too small
/// to change the tone (so a Euclidean dot at half tone is the diamond, whose corners meet the
/// neighbors' at single points).
fn spot_quadrant(u: f64, h: f64, kind: SpotKind) -> Vec<CubicBez> {
    let a = if u >= 0.5 {
        kind.max_size()
    } else {
        let sizes = kind.table().get_or_init(|| dot_sizes(kind));
        let x = (u / 0.5).clamp(0.0, 1.0) * SIZE_STEPS as f64;
        let i = (x.floor() as usize).min(SIZE_STEPS - 1);
        let (lo, hi) = (sizes.get(i).copied().unwrap_or(0.0), sizes.get(i + 1).copied().unwrap_or(0.0));
        lo + (hi - lo) * (x - i as f64)
    };
    mapped(&kind.quadrant(a), |p| Point::new(p.x * h, p.y * h))
}

/// A spot-function dot for tone `t` (0..1) in a cell of half side `h` centered on the origin: up to
/// half tone, the `kind` dot with the tone's area (Euclidean: a circle, then a rounded square that
/// touches the cell's diamond, [`euclidean_quadrant`]; Elliptical: an ellipse clipped to the cell's
/// sides and its middle-tone cut); past half, the cell with the dot of the opposite tone cut out at
/// each corner, so the dark joins up and the light becomes holes.
///
/// The holes belong to the cell corners: the hole at each corner is cut by that corner's tone in
/// `corners` (+x+y, −x+y, −x−y, +x−y), and a corner at or below half tone leaves a half-tone hole.
/// A cell up to half tone still darkens the parts of its corners that are past half, so the four
/// cells around a corner draw one hole between them.
///
/// The outline goes round the dark once: the dot and the dark corners are joined where they share
/// an edge, so no two subpaths overlap. Parts can meet at single points, in one outline that
/// touches itself there or in two. Tones nearer to half than [`HALF_TONE`] are half.
fn spot(t: f64, corners: [f64; 4], h: f64, kind: SpotKind) -> BezPath {
    let half = |v: f64| if (v - 0.5).abs() < HALF_TONE { 0.5 } else { v };
    let (t, corners) = (half(t), corners.map(half));
    if t <= 0.5 && corners.iter().all(|c| *c <= 0.5) {
        return four_quadrants(&spot_quadrant(t, h, kind));
    }
    if t >= 0.5 && corners.iter().all(|c| *c < 1.0) {
        let [q0, q1, q2, q3] = corners.map(|c| spot_quadrant((1.0 - c).min(0.5), h, kind));
        // A wide Elliptical hole reaches the y axis and starts with its side along it. [`around`]
        // leaves the sides of two such holes out; beside a hole that ends short of the axis, the
        // outline turns at the axis, which it would cut off.
        let reaches = |q: &[CubicBez]| q.first().is_some_and(|c| c.p0.x.min(c.p3.x) > h * (1.0 - SAME_POINT));
        if reaches(&q0) == reaches(&q1) && reaches(&q2) == reaches(&q3) {
            return around([
                reversed(&mapped(&q0, |p| Point::new(h - p.x, h - p.y))),
                mapped(&q1, |p| Point::new(p.x - h, h - p.y)),
                reversed(&mapped(&q2, |p| Point::new(p.x - h, p.y - h))),
                mapped(&q3, |p| Point::new(h - p.x, p.y - h)),
            ]);
        }
    }
    // Any other cell is joined from its parts: one lighter than half with a dark corner, one with a
    // full-tone corner, which has no hole, or one with holes that end apart. Every part lies on one
    // side of the half-tone dot's slanted edge, the cut line: the dot (past half, the half-tone dot
    // itself) inside it and the dark of each corner outside.
    let dot = if t > 0.0 { spot_quadrant(t.min(0.5), 1.0, kind) } else { vec![] };
    let (dot, dot_cut) = off_cut(dot, kind);
    let dark = corners.map(|c| DarkCorner::new(c, kind));
    let mut edges = Vec::with_capacity(40);
    for (k, corner) in dark.iter().enumerate() {
        // Corners 0 and 1, and 2 and 3, are mirror images across the y axis.
        let mut quarter = corner.edges(dark[k ^ 1].axis_end, kind);
        quarter.extend(&dot);
        quarter.extend(cut_edges(dot_cut, corner.cut, kind));
        edges.extend(match k {
            0 => mapped(&quarter, |p| Point::new(p.x * h, p.y * h)),
            1 => reversed(&mapped(&quarter, |p| Point::new(-p.x * h, p.y * h))),
            2 => mapped(&quarter, |p| Point::new(-p.x * h, -p.y * h)),
            _ => reversed(&mapped(&quarter, |p| Point::new(p.x * h, -p.y * h))),
        });
    }
    edges.retain(|c| c.p0.distance(c.p3) > SAME_POINT * h);
    joined_outlines(edges)
}

/// Points of a quadrant of half side 1 nearer than this are one point.
const SAME_POINT: f64 = 1e-9;

/// Tones this near half are half: closer, the roundings where a dot leaves the cut line would be
/// as small as [`SAME_POINT`].
const HALF_TONE: f64 = 1e-6;

/// The dark of one corner past half tone, in the first quadrant of half side 1: the quadrant
/// outside the half-tone dot and outside the corner's light hole.
struct DarkCorner {
    /// The hole's outline from the side x = 1 to the side y = 1 or the y axis, without its parts on
    /// the cut line (which can leave a gap in it) and on the y axis. `None` for a corner up to half
    /// tone.
    hole: Option<Vec<CubicBez>>,
    /// Where the dark lies along the cut line, as ranges of x.
    cut: [(f64, f64); 2],
    /// The dark lies along the y axis from the cut line up to this y.
    axis_end: f64,
}

impl DarkCorner {
    /// The dark of a corner of tone `c`.
    fn new(c: f64, kind: SpotKind) -> Self {
        if c <= 0.5 {
            return Self { hole: None, cut: [(0.0, 0.0); 2], axis_end: kind.cut_y(0.0) };
        }
        // The hole is the dot of the opposite tone centered on the corner; the cut line maps to
        // itself.
        let hole = reversed(&mapped(&spot_quadrant((1.0 - c).max(0.0), 1.0, kind), |p| Point::new(1.0 - p.x, 1.0 - p.y)));
        let (mut hole, light) = off_cut(hole, kind);
        // A hole that reaches the y axis ends with its part on the axis, from its lowest point up.
        let axis_end = match hole.last().copied() {
            Some(last) if last.p0.x.abs() < SAME_POINT && last.p3.x.abs() < SAME_POINT => {
                hole.pop();
                last.p0.y
            }
            _ => 1.0,
        };
        Self { hole: Some(hole), cut: [(0.0, light.0), (light.1, 1.0)], axis_end }
    }

    /// The edges of the dark off the cut line, counterclockwise, the dark of the corner across the
    /// y axis reaching up the axis to `beside`: the two join along the part of the axis they share.
    fn edges(&self, beside: f64, kind: SpotKind) -> Vec<CubicBez> {
        let Some(hole) = &self.hole else { return vec![] };
        let (right, top) = (Point::new(1.0, kind.cut_y(1.0)), Point::new(0.0, self.axis_end));
        // The hole can lie on the cut line at either end, where it is left out of `hole`.
        let from = hole.first().map_or(right, |c| c.p0);
        let to = hole.last().map_or(top, |c| c.p3);
        let mut out = vec![segment(right, if from.x > 1.0 - SAME_POINT { from } else { right })];
        out.extend(hole);
        if self.axis_end >= 1.0 {
            out.push(segment(to, top));
        }
        if self.axis_end > beside {
            out.push(segment(top, Point::new(0.0, beside)));
        }
        out
    }
}

/// `curves` without the one that lies on the cut line of `kind`, and the range of x it covers there
/// (empty without one).
fn off_cut(mut curves: Vec<CubicBez>, kind: SpotKind) -> (Vec<CubicBez>, (f64, f64)) {
    let on = |p: Point| (kind.cut_y(p.x) - p.y).abs() < SAME_POINT;
    // A rounding can start and end about as near the line as the straight edge it runs into.
    let length = |c: &CubicBez| c.p0.distance(c.p3);
    let on_cut = curves.iter().enumerate().filter(|(_, c)| on(c.p0) && on(c.p3) && length(c) > SAME_POINT);
    let longest = on_cut.max_by(|a, b| length(a.1).total_cmp(&length(b.1))).map(|(i, _)| i);
    let Some(c) = longest.map(|i| curves.remove(i)) else { return (curves, (0.0, 0.0)) };
    (curves, (c.p0.x.min(c.p3.x), c.p0.x.max(c.p3.x)))
}

/// The edges along the cut line, where the dark is on one side of it only: the dot lies inside it
/// over the range `dot` of x, and the dark corner outside it over the ranges `corner`.
fn cut_edges(dot: (f64, f64), corner: [(f64, f64); 2], kind: SpotKind) -> Vec<CubicBez> {
    let mut xs = [0.0, dot.0, dot.1, corner[0].1, corner[1].0, 1.0];
    xs.sort_by(f64::total_cmp);
    let at = |x: f64| Point::new(x, kind.cut_y(x));
    let within = |x: f64, r: (f64, f64)| r.0 < x && x < r.1;
    let mut out = vec![];
    for (a, b) in xs.iter().zip(xs.iter().skip(1)) {
        let mid = (a + b) / 2.0;
        match (within(mid, dot), corner.iter().any(|r| within(mid, *r))) {
            (true, false) => out.push(segment(at(*b), at(*a))),
            (false, true) => out.push(segment(at(*a), at(*b))),
            _ => {}
        }
    }
    out
}

/// The closed outlines that `edges` make end to end, straight edges in line with each other as one.
/// The edges leave every point as often as they reach it, so each outline goes on with the edge
/// that starts nearest to its end until its own start is as near.
fn joined_outlines(mut edges: Vec<CubicBez>) -> BezPath {
    let is_line = |c: &CubicBez| {
        let d = c.p3 - c.p0;
        [c.p1, c.p2].iter().all(|p| (*p - c.p0).cross(d).abs() < 1e-9 * d.hypot2())
    };
    let in_line = |a: &CubicBez, b: &CubicBez| {
        let (u, v) = (a.p3 - a.p0, b.p3 - b.p0);
        is_line(a) && is_line(b) && u.dot(v) > 0.0 && u.cross(v).abs() < 1e-9 * u.hypot() * v.hypot()
    };
    let mut bp = BezPath::new();
    while let Some(first) = edges.pop() {
        let (start, mut end) = (first.p0, first.p3);
        let mut ring = vec![first];
        while let Some((i, near)) = edges.iter().map(|c| c.p0.distance(end)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1)) {
            if end.distance(start) <= near {
                break;
            }
            let next = edges.swap_remove(i);
            end = next.p3;
            match ring.last_mut() {
                Some(last) if in_line(last, &next) => *last = segment(last.p0, next.p3),
                _ => ring.push(next),
            }
        }
        if let (Some(last), Some(head)) = (ring.last().copied(), ring.first_mut())
            && in_line(&last, head)
        {
            *head = segment(last.p0, head.p3);
            ring.pop();
        }
        let Some(head) = ring.first() else { continue };
        bp.move_to(head.p0);
        for c in &ring {
            if is_line(c) { bp.line_to(c.p3) } else { bp.curve_to(c.p1, c.p2, c.p3) }
        }
        bp.close_path();
    }
    bp
}

/// The dots that grow past their cell's sides: drawn clipped to the cell, so neighbors meet along
/// the shared side instead of overlapping, sized so the clipped dot covers the tone, and the whole
/// cell at full tone.
#[derive(Clone, Copy)]
enum CellKind {
    Circle,
    /// 1.69 times as wide as tall.
    Ellipse,
    Diamond,
}

static CELL_CIRCLE: OnceLock<Vec<f64>> = OnceLock::new();
static CELL_ELLIPSE: OnceLock<Vec<f64>> = OnceLock::new();
static CELL_DIAMOND: OnceLock<Vec<f64>> = OnceLock::new();

impl CellKind {
    /// The first quadrant of the dot of size `r` clipped to the quadrant [0, 1]², from the x axis to
    /// the y axis. Circle: radius `r`; Ellipse: semi-axes 1.3 `r` and `r` / 1.3; Diamond: half
    /// diagonal `r`.
    fn quadrant(self, r: f64) -> Vec<CubicBez> {
        let corner = Point::new(1.0, 1.0);
        match self {
            CellKind::Diamond if r <= 1.0 => vec![segment(Point::new(r, 0.0), Point::new(0.0, r))],
            CellKind::Diamond if r < 2.0 => vec![
                segment(Point::new(1.0, 0.0), Point::new(1.0, r - 1.0)),
                segment(Point::new(1.0, r - 1.0), Point::new(r - 1.0, 1.0)),
                segment(Point::new(r - 1.0, 1.0), Point::new(0.0, 1.0)),
            ],
            CellKind::Diamond => vec![segment(Point::new(1.0, 0.0), corner), segment(corner, Point::new(0.0, 1.0))],
            CellKind::Circle | CellKind::Ellipse => {
                let (a, b) = if matches!(self, CellKind::Circle) { (r, r) } else { (1.3 * r, r / 1.3) };
                // The ellipse stays inside x ≤ 1 from angle tx and inside y ≤ 1 up to angle ty.
                let tx = (1.0 / a).min(1.0).acos();
                let ty = (1.0 / b).min(1.0).asin();
                if tx >= ty {
                    return vec![segment(Point::new(1.0, 0.0), corner), segment(corner, Point::new(0.0, 1.0))];
                }
                let at = |th: f64| Point::new(a * th.cos(), b * th.sin());
                let mut out = vec![];
                if a > 1.0 {
                    out.push(segment(Point::new(1.0, 0.0), at(tx)));
                }
                ellipse_arc(&mut out, a, b, tx, ty);
                if b > 1.0 {
                    out.push(segment(at(ty), Point::new(0.0, 1.0)));
                }
                out
            }
        }
    }

    /// The size at which the dot covers the whole quadrant.
    fn max_size(self) -> f64 {
        match self {
            CellKind::Circle => std::f64::consts::SQRT_2,
            // 1 / (1.3 r)² + (1.3 / r)² = 1 at the corner.
            CellKind::Ellipse => (1.0 / 1.69 + 1.69_f64).sqrt(),
            CellKind::Diamond => 2.0,
        }
    }

    fn table(self) -> &'static OnceLock<Vec<f64>> {
        match self {
            CellKind::Circle => &CELL_CIRCLE,
            CellKind::Ellipse => &CELL_ELLIPSE,
            CellKind::Diamond => &CELL_DIAMOND,
        }
    }

    /// For tones `k / SIZE_STEPS`, the size of the dot whose clipped quadrant covers that tone.
    fn sizes(self) -> Vec<f64> {
        (0..=SIZE_STEPS)
            .map(|k| {
                let target = k as f64 / SIZE_STEPS as f64;
                let (mut lo, mut hi) = (0.0, self.max_size());
                for _ in 0..50 {
                    let mid = (lo + hi) / 2.0;
                    if curves_area(&self.quadrant(mid)) < target { lo = mid } else { hi = mid }
                }
                (lo + hi) / 2.0
            })
            .collect()
    }
}

/// The size of the `kind` dot whose quadrant clipped to the cell covers tone `t` (0..1), from the
/// kind's table ([`CellKind::sizes`]).
fn cell_size(t: f64, kind: CellKind) -> f64 {
    let sizes = kind.table().get_or_init(|| kind.sizes());
    let x = t.clamp(0.0, 1.0) * SIZE_STEPS as f64;
    let i = (x.floor() as usize).min(SIZE_STEPS - 1);
    let (lo, hi) = (sizes.get(i).copied().unwrap_or(0.0), sizes.get(i + 1).copied().unwrap_or(0.0));
    lo + (hi - lo) * (x - i as f64)
}

/// The `kind` dot for tone `t` (0..1) in a cell of half side `h` centered on the origin, clipped to
/// the cell ([`CellKind`]).
fn cell_dot(t: f64, h: f64, kind: CellKind) -> PathData {
    let r = cell_size(t, kind);
    if matches!(kind, CellKind::Circle | CellKind::Ellipse) {
        let (a, b) = if matches!(kind, CellKind::Circle) { (r, r) } else { (1.3 * r, r / 1.3) };
        if t > 0.0 && a <= 1.0 && b <= 1.0 {
            return shapes::ellipse(Rect::new(-a * h, -b * h, a * h, b * h));
        }
    }
    let q1 = mapped(&kind.quadrant(r), |p| Point::new(p.x * h, p.y * h));
    PathData::from_bezpath(&four_quadrants(&q1))
}

/// The closed path through `q1` (from the x axis to the y axis) and its mirror images in the other
/// three quadrants, counterclockwise. Quadrants that meet on an axis are joined without an anchor
/// of their own at the join.
fn four_quadrants(q1: &[CubicBez]) -> BezPath {
    around([
        q1.to_vec(),
        reversed(&mapped(q1, |p| Point::new(-p.x, p.y))),
        mapped(q1, |p| Point::new(-p.x, -p.y)),
        reversed(&mapped(q1, |p| Point::new(p.x, -p.y))),
    ])
}

/// The closed path through the curves of the four quadrants in turn (+x+y, −x+y, −x−y, +x−y),
/// each running counterclockwise, along the dot or round the light hole on the cell's corner. Where
/// a quadrant ends away from where the next one starts, a line joins them; where they meet, they
/// are joined without an anchor of their own at the join.
fn around(quadrants: [Vec<CubicBez>; 4]) -> BezPath {
    let mut bp = BezPath::new();
    let mut end: Option<Point> = None;
    // A piece lying on an axis would be drawn back over by its mirror image, so it is left out.
    let on_axis = |c: &CubicBez| {
        let pts = [c.p0, c.p1, c.p2, c.p3];
        pts.iter().all(|p| p.x.abs() < 1e-9) || pts.iter().all(|p| p.y.abs() < 1e-9)
    };
    let mut add = |curves: Vec<CubicBez>| {
        for (k, c) in curves.iter().filter(|c| !on_axis(c)).enumerate() {
            if k == 0 {
                match end {
                    None => bp.move_to(c.p0),
                    Some(e) if e.distance(c.p0) < 1e-9 => {}
                    Some(_) => bp.line_to(c.p0),
                }
            }
            bp.curve_to(c.p1, c.p2, c.p3);
            end = Some(c.p3);
        }
    };
    for q in quadrants {
        add(q);
    }
    if end.is_some() {
        bp.close_path();
    }
    bp
}

/// One screen: its ink and angle, and how to read its tone from a sampled pixel.
struct Screen {
    paint: Color,
    angle: f64,
    /// Index into the sampled pixel (unused for mono, CMYK inks for cmyk).
    channel: usize,
}

/// The sampled art: `w`×`h` pixels of 4 bytes over `region` at `scale` px/pt.
pub struct Samples {
    px: Vec<u8>,
    w: usize,
    h: usize,
    region: Rect,
    scale: f64,
    /// Mono: tones are 1 − lightness of RGBA pixels drawn on white; CMYK: ink amounts.
    mono: bool,
    invert: bool,
    /// Which pixels hold the art without the paper around it ([`Self::within`]); empty when the
    /// pixels are as drawn.
    art: Vec<bool>,
}

impl Samples {
    /// Pixels `px` (`w`×`h`, 4 bytes each) over `region` at `scale` px/pt; `None` when there are
    /// fewer bytes than that.
    pub fn new(px: Vec<u8>, (w, h): (usize, usize), region: Rect, scale: f64, mono: bool, invert: bool) -> Option<Self> {
        (px.len() >= w.checked_mul(h)?.checked_mul(4)?).then_some(Self { px, w, h, region, scale, mono, invert, art: vec![] })
    }

    /// The samples with the paper taken out of the pixels on the edge of the outline the dots are
    /// clipped to, whose `coverage` of each pixel is a byte (255: the whole pixel). A pixel the
    /// outline covers in part mixes the art with what is drawn around it, so it takes the value
    /// that gives the pixel when mixed with its surroundings by that share. Where two of `paints`,
    /// the bounds of the art's paints ([`paint_bounds`]), meet, a pixel that overlapping paint
    /// explains takes the nearby interior value. Pixels just outside take the value of the art
    /// beside them. `None` when `coverage` is not one byte for each pixel.
    pub fn within(mut self, coverage: &[u8], paints: &[Rect]) -> Option<Self> {
        let count = self.w * self.h;
        if coverage.len() != count {
            return None;
        }
        self.art = coverage.iter().map(|c| *c > 0).collect();
        let shared = self.shared_pixels(paints);
        let overlaps = |i: usize| shared.get(i).is_some_and(|s| *s);
        let edge: Vec<(usize, [u8; 4])> =
            (0..count).filter(|i| coverage[*i] < 255).filter_map(|i| self.art_value(coverage, i, overlaps(i)).map(|value| (i, value))).collect();
        for (i, value) in edge {
            self.px[i * 4..][..4].copy_from_slice(&value);
            self.art[i] = true;
        }
        Some(self)
    }

    /// Which pixels two or more of `paints`, grown by the two pixels that [`Self::art_value`] reads
    /// around one, reach; empty when no two are given.
    fn shared_pixels(&self, paints: &[Rect]) -> Vec<bool> {
        if paints.len() < 2 {
            return vec![];
        }
        if paints.iter().filter(|r| !r.is_finite()).count() > 1 {
            return vec![true; self.w * self.h];
        }
        let span = |from: f64, to: f64, start: f64, size: usize| {
            let at = |v: f64| ((v - start) * self.scale).clamp(-2.0, size as f64 + 2.0);
            let (first, last) = ((at(from).floor() - 2.0).max(0.0) as usize, (at(to).ceil() + 2.0).max(0.0) as usize);
            (first.min(size), last.min(size))
        };
        let across = |r: &Rect| (span(r.x0, r.x1, self.region.x0, self.w), span(r.y0, r.y1, self.region.y0, self.h));
        let spans: Vec<_> = paints.iter().map(across).collect();
        // A few paints apart from each other need no grid.
        let meet = |a: (usize, usize), b: (usize, usize)| a.0 < b.1 && b.0 < a.1;
        let any_meet = || spans.iter().enumerate().any(|(i, a)| spans[..i].iter().any(|b| meet(a.0, b.0) && meet(a.1, b.1)));
        if spans.len() <= 64 && !any_meet() {
            return vec![];
        }
        // Each rectangle marks its corners, and the running sums over rows and columns give how
        // many cover a pixel.
        let across = self.w + 1;
        let mut counts = vec![0_i64; across * (self.h + 1)];
        for ((x0, x1), (y0, y1)) in spans {
            for (x, y, n) in [(x0, y0, 1), (x1, y0, -1), (x0, y1, -1), (x1, y1, 1)] {
                counts[y * across + x] += n;
            }
        }
        let mut above = vec![0_i64; self.w];
        let mut shared = Vec::with_capacity(self.w * self.h);
        for row in counts.chunks_exact(across).take(self.h) {
            let mut along = 0;
            for (above, n) in above.iter_mut().zip(row) {
                along += n;
                *above += along;
                shared.push(*above > 1);
            }
        }
        shared
    }

    /// The pixels up to `reach` columns and rows from pixel `i`, itself included.
    fn pixels_near(&self, i: usize, reach: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, x, y) = (self.w, i % self.w, i / self.w);
        let (x0, x1) = (x.saturating_sub(reach), (x + reach).min(self.w - 1));
        (y.saturating_sub(reach)..=(y + reach).min(self.h - 1)).flat_map(move |y| (x0..=x1).map(move |x| y * w + x))
    }

    /// The art's value at pixel `i` ([`Self::within`]). A pixel at least half covered is read by
    /// itself. A pixel covered less, whose rounding would be magnified, or one beside the art is
    /// read with the art's pixels around it, each by its share. `None` with no art beside it.
    fn art_value(&self, coverage: &[u8], i: usize, may_overlap: bool) -> Option<[u8; 4]> {
        if coverage[i] == 0 && !self.pixels_near(i, 1).any(|k| coverage[k] > 0) {
            return None;
        }
        let read = |reach| {
            let (mut sum, mut raw, mut surroundings) = ([0.0; 4], [0.0; 4], [0.0; 4]);
            let (mut shares, mut count, mut partial) = (0.0, 0.0, 0.0_f64);
            for k in self.pixels_near(i, reach).filter(|&k| coverage[k] > 0) {
                let share = f64::from(coverage[k]) / 255.0;
                let around = if share < 1.0 {
                    partial += 1.0;
                    self.around_art(coverage, k)
                } else {
                    [0.0; 4]
                };
                for (c, v) in sum.iter_mut().enumerate() {
                    let seen = f64::from(self.px[k * 4 + c]);
                    *v += seen - (1.0 - share) * around[c];
                    raw[c] += seen;
                    surroundings[c] += around[c];
                }
                shares += share;
                count += 1.0;
            }
            (sum.map(|v| v / shares), surroundings.map(|v| v / partial.max(1.0)), raw.map(|v| v / count), shares)
        };
        let reach = if coverage[i] >= 128 { 0 } else { 1 };
        let (mut value, mut around, mut seen, mut shares) = read(reach);
        if shares < 0.5 {
            (value, around, seen, shares) = read(2);
        }
        // Allow for rounding to whole levels in the pixels and coverage.
        let near = 1.0 + 1.0 / shares.min(1.0);
        let whole = [1, 2].into_iter().find_map(|reach| {
            self.pixels_near(i, reach).filter(|k| coverage[*k] == 255).fold(None, |range: Option<[(f64, f64); 4]>, k| {
                let at: [f64; 4] = std::array::from_fn(|c| f64::from(self.px[k * 4 + c]));
                Some(range.map_or(at.map(|v| (v, v)), |r| std::array::from_fn(|c| (r[c].0.min(at[c]), r[c].1.max(at[c])))))
            })
        });
        Some(std::array::from_fn(|c| {
            let v = value[c].clamp(0.0, 255.0);
            let own = match whole {
                Some(range) => v.clamp(range[c].0, range[c].1),
                None if v < 127.5 => 0.0,
                None => 255.0,
            };
            let overlap =
                may_overlap && whole.is_some() && ((v < own && own < around[c] && seen[c] >= own) || (v > own && own > around[c] && seen[c] <= own));
            (if overlap || (v - own).abs() <= near { own } else { v }).round() as u8
        }))
    }

    /// What is drawn around the art beside pixel `i`: the mean of the nearest pixels the outline
    /// does not reach, which hold the paper or what the art paints past its outline (a stroke, a
    /// shadow). With none near, the paper: white, or no ink.
    fn around_art(&self, coverage: &[u8], i: usize) -> [f64; 4] {
        for reach in [1, 2] {
            let (mut sum, mut n) = ([0.0; 4], 0.0);
            for k in self.pixels_near(i, reach).filter(|k| coverage[*k] == 0) {
                n += 1.0;
                for (c, v) in sum.iter_mut().enumerate() {
                    *v += f64::from(self.px[k * 4 + c]);
                }
            }
            if n > 0.0 {
                return sum.map(|v| v / n);
            }
        }
        [if self.mono { 255.0 } else { 0.0 }; 4]
    }

    /// The samples of a cell (as [`Self::cell_points`]) that show the art: `inside`, those inside
    /// its outline, or with none, those on pixels that hold it ([`Self::within`]). `None` when the
    /// cell has neither.
    fn art_mask(&self, c: Point, s: f64, rot: Affine, inside: u16) -> Option<u16> {
        if inside != 0 {
            return Some(inside);
        }
        let mask = Self::cell_points(c, s, rot).enumerate().filter(|(_, p)| self.is_art(*p)).fold(0, |mask, (k, _)| mask | 1 << k);
        (mask != 0).then_some(mask)
    }

    /// Whether the pixel at document point `p` holds the art without the paper ([`Self::within`]).
    fn is_art(&self, p: Point) -> bool {
        !self.art.is_empty() && self.index(p).is_some_and(|i| self.art[i / 4])
    }

    /// The index of the pixel at document point `p`, `None` outside the samples.
    fn index(&self, p: Point) -> Option<usize> {
        let x = ((p.x - self.region.x0) * self.scale).floor();
        let y = ((p.y - self.region.y0) * self.scale).floor();
        (x >= 0.0 && y >= 0.0 && (x as usize) < self.w && (y as usize) < self.h).then(|| (y as usize * self.w + x as usize) * 4)
    }

    fn byte(&self, i: usize, k: usize) -> f64 {
        self.px.get(i + k).copied().unwrap_or(0) as f64 / 255.0
    }

    /// The tone (0..1) of `channel` at document point `p`.
    fn tone(&self, p: Point, channel: usize) -> f64 {
        let Some(i) = self.index(p) else { return if self.invert { 1.0 } else { 0.0 } };
        let t =
            if self.mono { 1.0 - (0.2126 * self.byte(i, 0) + 0.7152 * self.byte(i, 1) + 0.0722 * self.byte(i, 2)) } else { self.byte(i, channel) };
        if self.invert { 1.0 - t } else { t }
    }

    /// The 3 × 3 sample points of a cell of side `s` at `c` turned by `rot`.
    fn cell_points(c: Point, s: f64, rot: Affine) -> impl Iterator<Item = Point> {
        (0..9).map(move |k| c + (rot * Point::new((f64::from(k / 3) - 1.0) * s / 3.0, (f64::from(k % 3) - 1.0) * s / 3.0)).to_vec2())
    }

    /// The mean tone over a cell of side `s` at `c` turned by `rot` (3 × 3 samples).
    fn cell_tone(&self, c: Point, s: f64, rot: Affine, channel: usize) -> f64 {
        Self::cell_points(c, s, rot).map(|p| self.tone(p, channel)).sum::<f64>() / 9.0
    }

    /// The points of a cell (as [`Self::cell_points`]) whose bit is set in `mask` (bit `k` for
    /// point `k`).
    fn masked_points(c: Point, s: f64, rot: Affine, mask: u16) -> impl Iterator<Item = Point> {
        Self::cell_points(c, s, rot).enumerate().filter(move |(k, _)| mask & 1 << k != 0).map(|(_, p)| p)
    }

    /// The mean tone over the samples of a cell (as [`Self::cell_tone`]) in `mask`
    /// ([`Self::masked_points`]); `None` when `mask` holds none.
    fn cell_tone_of(&self, c: Point, s: f64, rot: Affine, channel: usize, mask: u16) -> Option<f64> {
        let (sum, n) = Self::masked_points(c, s, rot, mask).fold((0.0, 0u32), |(sum, n), p| (sum + self.tone(p, channel), n + 1));
        (n > 0).then(|| sum / f64::from(n))
    }

    /// The mean color over the samples of a cell in `mask` (as [`Self::cell_tone_of`]; white
    /// outside the samples, all nine samples when `mask` holds none), each channel rounded to
    /// [`COLOR_LEVELS`] steps.
    fn cell_color(&self, c: Point, s: f64, rot: Affine, mask: u16) -> [u8; 3] {
        let mask = if mask & ALL_SAMPLES == 0 { ALL_SAMPLES } else { mask };
        let mut sum = [0.0; 3];
        let mut n = 0u32;
        for p in Self::masked_points(c, s, rot, mask) {
            n += 1;
            for (k, v) in sum.iter_mut().enumerate() {
                *v += self.index(p).map_or(1.0, |i| self.byte(i, k));
            }
        }
        sum.map(|v| (v / f64::from(n) * COLOR_LEVELS).round().clamp(0.0, COLOR_LEVELS) as u8)
    }
}

/// A halftone's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Halftone {
    pub shape: DotShape,
    /// Lines per inch.
    pub frequency: f64,
    /// Degrees.
    pub angle: f64,
    /// One screen in `color` (else four CMYK screens).
    pub mono: bool,
    pub color: Color,
    /// Mono: each dot in the art's colour under it instead of `color`.
    pub from_art: bool,
    /// Dots for light tones.
    pub invert: bool,
    /// The dots clipped to the art's outline.
    pub clip: bool,
    /// How tones turn into dots.
    pub screening: Screening,
    /// CMYK: each ink's own angle and whether it shows, in the order of [`INKS`].
    pub inks: [Ink; 4],
}

impl Halftone {
    /// The settings of `n`'s last visible Vector Halftone effect, its values brought into range.
    pub fn of(n: &Node) -> Option<Self> {
        let e = n.appearance.effects.iter().rev().find(|e| e.visible && e.id == HALFTONE)?;
        Some(Self::from_params(&e.params))
    }

    /// The settings the effect's parameters `p` hold, brought into range as [`Halftone::of`] brings them.
    pub fn from_params(p: &Value) -> Self {
        // A named style sets the shape and angle over the stored ones (which hold the defaults).
        let styled = style(text(p, "style", "custom")).flatten();
        Self {
            shape: styled.map_or_else(|| DotShape::parse(text(p, "shape", "circle")).unwrap_or(DotShape::Circle), |s| s.0),
            frequency: num(p, "frequency", 20.0).clamp(1.0, 300.0),
            angle: styled.map_or_else(|| num(p, "angle", 45.0), |s| s.1),
            mono: !text(p, "mode", "mono").eq_ignore_ascii_case("cmyk"),
            color: crate::raster::color_param(p, Color::BLACK),
            from_art: flag(p, "fromArt", false),
            invert: flag(p, "invert", false),
            clip: flag(p, "clip", true),
            // An unknown screening draws as AM; the settings are brought into range.
            screening: Screening::parse(
                text(p, "screening", "am"),
                ScreeningSettings {
                    min_dot: num(p, "minDot", MIN_DOT_DEFAULT).clamp(*MIN_DOT_RANGE.start(), *MIN_DOT_RANGE.end()),
                    spread: num(p, "spread", SPREAD_DEFAULT).clamp(*SPREAD_RANGE.start(), *SPREAD_RANGE.end()),
                    seed: (num(p, "seed", 0.0).max(0.0) as u64).min(MAX_SEED),
                },
            )
            .unwrap_or(Screening::Am),
            inks: Self::inks_of(p),
        }
    }

    /// The inks' settings `p` holds, each left out taking its default ([`Ink::defaults`]).
    fn inks_of(p: &Value) -> [Ink; 4] {
        let defaults = Ink::defaults();
        std::array::from_fn(|k| {
            let (angle, visible) = ink_keys(INKS[k].0);
            Ink { angle: num(p, &angle, defaults[k].angle), visible: flag(p, &visible, true) }
        })
    }

    /// The side of a cell in points.
    pub fn cell(&self) -> f64 {
        72.0 / self.frequency
    }

    /// A conservative bound on dot reach past the art, in points.
    pub fn dot_reach(&self) -> f64 {
        if self.clip { 0.0 } else { self.unclipped_dot_reach() }
    }

    /// A conservative bound on dot reach past the art without clipping, in points.
    pub fn unclipped_dot_reach(&self) -> f64 {
        // Rotated cells reach past their samples, and scattered dots can merge across cells.
        2.0 * self.cell()
    }

    /// Whether [`Screening::Scattered`] can't place dots over `bounds`: its dots are placed in
    /// numbered cells, which no longer tell apart past [`scattered::FARTHEST`].
    pub fn too_far(&self, bounds: Rect) -> bool {
        matches!(self.screening, Screening::Scattered { .. })
            && [bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().any(|v| v.abs() / self.cell() > scattered::FARTHEST)
    }

    /// Where the art over `bounds` is sampled and at how many pixels per point: about four pixels per
    /// cell, at most [`MAX_SAMPLE_PIXELS`] pixels in total and within the renderer's side limit,
    /// including padding. `None` when `bounds` have no area, the screen would have more than
    /// [`MAX_CELLS`] cells, or they are [`Self::too_far`]. Scattered counts its
    /// padded whole cells; the other screenings use the largest rotated-grid estimate.
    pub fn plan(&self, bounds: Rect) -> Option<(Rect, f64)> {
        let cell = self.cell();
        if !(bounds.width() > 0.0 && bounds.height() > 0.0 && bounds.area().is_finite()) {
            return None;
        }
        let cells = if matches!(self.screening, Screening::Scattered { .. }) {
            scattered::cell_count(bounds, cell)
        } else {
            // The grid turned by the screen angle covers at most (w + h)² / 2.
            (bounds.width() + bounds.height()).powi(2) / 2.0 / (cell * cell)
        };
        if cells > MAX_CELLS {
            return None;
        }
        if self.too_far(bounds) {
            return None;
        }
        let region = bounds.inflate(cell, cell);
        let scale =
            (4.0 / cell).clamp(0.01, 16.0).min((MAX_SAMPLE_PIXELS / region.area()).sqrt()).min(MAX_SAMPLE_SIDE / region.width().max(region.height()));
        Some((region, scale))
    }

    /// Counts the steps of sampling the art over `region` at `scale` ([`Self::plan`]) and making its
    /// dots, as steps of 3D geometry ([`spend_geometry_work`]): each pixel, and each cell of each
    /// screen's grid, which covers the box around the region turned by the screen's angle. Scattered
    /// dots have no grid, and about one cell each.
    pub fn count_work(&self, region: Rect, scale: f64) {
        let (area, cell) = (region.area(), self.cell());
        let scattered = matches!(self.screening, Screening::Scattered { .. });
        let grid = |sc: &Screen| {
            if scattered {
                return area;
            }
            let (sin, cos) = sc.angle.to_radians().sin_cos();
            let (sin, cos) = (sin.abs(), cos.abs());
            (region.width() * cos + region.height() * sin) * (region.width() * sin + region.height() * cos)
        };
        let cells = self.screens().iter().map(grid).sum::<f64>() / (cell * cell);
        spend_geometry_work((area * scale * scale + cells * CELL_WORK) as usize);
    }

    /// The screens, bottom to top. CMYK leaves out the inks that are not shown, and turns each
    /// ink's screen by its own angle from the halftone's. Stored settings with every ink hidden,
    /// which the commands refuse, draw all four inks.
    fn screens(&self) -> Vec<Screen> {
        let angle = self.angle;
        if self.mono {
            return vec![Screen { paint: self.color, angle, channel: 0 }];
        }
        let all = self.inks.iter().all(|ink| !ink.visible);
        // Bottom to top: yellow, magenta, cyan, black.
        [
            (2, Color::cmyk(0.0, 0.0, 1.0, 0.0)),
            (1, Color::cmyk(0.0, 1.0, 0.0, 0.0)),
            (0, Color::cmyk(1.0, 0.0, 0.0, 0.0)),
            (3, Color::cmyk(0.0, 0.0, 0.0, 1.0)),
        ]
        .into_iter()
        .filter(|&(channel, _)| all || self.inks[channel].visible)
        .map(|(channel, paint)| {
            let ink = self.inks[channel].angle;
            // A huge angle would swallow a small one in the sum or add up past the largest number,
            // so whole turns are dropped from both first.
            const WHOLE: f64 = 1.0e6;
            let turned = if angle.abs() <= WHOLE && ink.abs() <= WHOLE { angle + ink } else { angle.rem_euclid(360.0) + ink.rem_euclid(360.0) };
            Screen { paint, angle: turned, channel }
        })
        .collect()
    }

    /// The dots of the art `samples` show over `bounds`, one path per ink (per colour with
    /// `fromArt`) in paint order, each clipped to `outline` when given, and how many dots there are
    /// (with [`Screening::Scattered`], dots that have run together count as one).
    pub fn layers(&self, samples: &Samples, bounds: Rect, outline: Option<&(BezPath, FillRule)>) -> (Vec<(PathData, Color)>, usize) {
        if let Screening::Scattered { spread, seed } = self.screening {
            return self.scattered_layers(samples, bounds, outline, spread, seed);
        }
        let cell = self.cell();
        let mut layers = vec![];
        let mut count = 0;
        for sc in self.screens() {
            let dots = screen_dots(samples, bounds, cell, &sc, self.shape, self.screening, outline);
            count += dots.len();
            let merge = |dots| {
                let path = merged(dots, outline);
                if !self.shape.holes_on_corners() {
                    return path;
                }
                let slack = outline.map_or(0.0, |(bp, _)| seams::clip_shift(bp, &path));
                seams::join(path, cell, sc.angle, slack)
            };
            if self.mono && self.from_art {
                let rot = Affine::rotate(sc.angle.to_radians());
                let mut by_color: BTreeMap<[u8; 3], Vec<PathData>> = BTreeMap::new();
                for (dot, c, mask) in dots {
                    by_color.entry(samples.cell_color(c, cell, rot, mask)).or_default().push(dot);
                }
                for (rgb, dots) in by_color {
                    layers.push((merge(dots), art_color(rgb)));
                }
            } else {
                layers.push((merge(dots.into_iter().map(|d| d.0).collect()), sc.paint));
            }
        }
        layers.retain(|(path, _)| !path.is_empty());
        (layers, count)
    }

    /// [`Self::layers`] with [`Screening::Scattered`], making up to four screens together
    /// according to their padded candidate scratch memory.
    fn scattered_layers(
        &self,
        samples: &Samples,
        bounds: Rect,
        outline: Option<&(BezPath, FillRule)>,
        spread: f64,
        seed: u64,
    ) -> (Vec<(PathData, Color)>, usize) {
        let colors = self.mono && self.from_art;
        let radii = scattered::Radii::of(spread);
        let make = |sc: &Screen| {
            let screen = scattered::Screen { cell: self.cell(), channel: sc.channel, radii: &radii, seed, outline, colors };
            let ink = screen.ink(samples, bounds);
            if !colors {
                return (vec![(merged(ink.shapes.into_iter().map(|s| s.0).collect(), outline), sc.paint)], ink.count);
            }
            let mut by_color: BTreeMap<[u8; 3], Vec<PathData>> = BTreeMap::new();
            for (shape, color) in ink.shapes {
                by_color.entry(color).or_default().push(shape);
            }
            (by_color.into_iter().map(|(rgb, shapes)| (merged(shapes, outline), art_color(rgb))).collect(), ink.count)
        };
        let at_once = scattered::batch_size(bounds, self.cell());
        let made: Vec<(Vec<(PathData, Color)>, usize)> =
            self.screens().chunks(at_once).flat_map(|screens| vectorcraft_trace::parallel_map(screens, make)).collect();
        let count = made.iter().map(|m| m.1).sum();
        (made.into_iter().flat_map(|m| m.0).filter(|(path, _)| !path.is_empty()).collect(), count)
    }
}

/// The color [`Samples::cell_color`] gives as `rgb`.
fn art_color(rgb: [u8; 3]) -> Color {
    Color::from_display_rgb(rgb.map(|v| (f64::from(v) / COLOR_LEVELS) as f32))
}

/// Which sample points of a screen's cells lie inside an outline: the outline turned into screen
/// space and flattened into lines, and where those lines cross each row of sample points.
struct Inside {
    rule: FillRule,
    cell: f64,
    /// The cell row of the first sample row.
    j0: i64,
    /// For each sample row (three per cell row, top to bottom), the x of each crossing in order,
    /// each with the sum of the directions of it and of every crossing after it.
    rows: Vec<Vec<(f64, i32)>>,
}

impl Inside {
    /// `outline` read along the sample rows of cell rows `j0..=j1` of a grid of side `cell` turned
    /// by `rot` (the rows of [`Samples::cell_points`]). Each line is added only to the rows it
    /// spans.
    fn new((path, rule): &(BezPath, FillRule), rot: Affine, cell: f64, j0: i64, j1: i64) -> Self {
        let mut lines = vec![];
        let (mut start, mut last) = (None::<Point>, Point::ZERO);
        let close = |start: &mut Option<Point>, last: Point, lines: &mut Vec<(Point, Point)>| {
            if let Some(s) = start.take() {
                lines.push((last, s));
            }
        };
        // Every subpath is closed, as the fill it clips to is.
        let inv = rot.inverse();
        craft_geom::kurbo::flatten(path.elements().iter().map(|el| inv * *el), cell / 64.0, |el| match el {
            PathEl::MoveTo(p) => {
                close(&mut start, last, &mut lines);
                (start, last) = (Some(p), p);
            }
            PathEl::LineTo(p) => {
                lines.push((last, p));
                last = p;
            }
            PathEl::ClosePath => close(&mut start, last, &mut lines),
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        });
        close(&mut start, last, &mut lines);
        // Row `n` runs at about y0 + n × step, at the y computed as the sample points of its cell
        // row compute it, so a sample on a side of the outline is classed by the same half-open
        // rule wherever it lies.
        let count = usize::try_from(j1 - j0 + 1).unwrap_or(0) * 3;
        let (y0, step) = ((j0 as f64 + 0.5) * cell - cell / 3.0, cell / 3.0);
        let row_y = |n: usize| (j0 as f64 + (n / 3) as f64 + 0.5) * cell + ((n % 3) as f64 - 1.0) * cell / 3.0;
        let mut rows: Vec<Vec<(f64, i32)>> = vec![vec![]; count];
        for (p, q) in lines {
            // A line crosses the rows at y with min ≤ y < max; the range is widened by a row
            // and each row checked exactly.
            let first = (((p.y.min(q.y) - y0) / step).floor() - 1.0).max(0.0);
            let last = (((p.y.max(q.y) - y0) / step).ceil() + 1.0).min(count as f64 - 1.0);
            if first > last {
                continue;
            }
            for (n, row) in rows.iter_mut().enumerate().take(last as usize + 1).skip(first as usize) {
                let y = row_y(n);
                if (p.y <= y) != (q.y <= y) {
                    row.push((p.x + (y - p.y) * (q.x - p.x) / (q.y - p.y), if q.y > p.y { 1 } else { -1 }));
                }
            }
        }
        for row in &mut rows {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut w = 0;
            for c in row.iter_mut().rev() {
                w += c.1;
                c.1 = w;
            }
        }
        Self { rule: *rule, cell, j0, rows }
    }

    /// Whether sample `k` ([`Samples::cell_points`]) of cell `i`, `j` lies inside the outline.
    fn contains(&self, i: i64, j: i64, k: usize) -> bool {
        let r = usize::try_from(j - self.j0).ok().and_then(|r| r.checked_mul(3)).map(|r| r + k % 3);
        let Some(row) = r.and_then(|r| self.rows.get(r)) else { return false };
        let x = (i as f64 + 0.5) * self.cell + ((k / 3) as f64 - 1.0) * self.cell / 3.0;
        // The winding number: the directions of the crossings after x.
        let w = row.get(row.partition_point(|c| c.0 <= x)).map_or(0, |c| c.1);
        match self.rule {
            FillRule::NonZero => w != 0,
            FillRule::EvenOdd => w % 2 != 0,
        }
    }

    /// The samples of cell `i`, `j` inside the outline, bit `k` for sample `k`
    /// ([`Samples::cell_points`]).
    fn mask(&self, i: i64, j: i64) -> u16 {
        (0..9).filter(|k| self.contains(i, j, *k)).fold(0, |m, k| m | 1 << k)
    }
}

/// The dots of one screen over `bounds`, each with its cell's centre and the samples its tone and
/// color are read from ([`Samples::masked_points`]). Clipped to `outline`, every shape takes its
/// tones from the samples that show the art ([`Samples::art_mask`]): a cell on the art's edge does
/// not average in the white around the art, and a corner's tone is the mean of the surrounding
/// cells with such a sample, so the edge does not cut lighter holes than the interior. A cell with
/// none keeps the tone of all its samples, and so does a corner whose cells have none. With
/// [`Screening::Hybrid`], the dots and corners are set by [`hybrid_tones`]; the
/// [`DotShape::cell_kind`] shapes then read their corners' tones as the mean of the cells around
/// each. The other screenings close a hole of less than [`MIN_TONE`]: in the cell's own dot, and
/// on a corner in every cell that shares it.
fn screen_dots(
    samples: &Samples,
    bounds: Rect,
    cell: f64,
    sc: &Screen,
    shape: DotShape,
    screening: Screening,
    outline: Option<&(BezPath, FillRule)>,
) -> Vec<(PathData, Point, u16)> {
    let rot = Affine::rotate(sc.angle.to_radians());
    let inv = rot.inverse();
    // The grid covers the bounds in screen space.
    let corners =
        [bounds.origin(), Point::new(bounds.x1, bounds.y0), Point::new(bounds.x1, bounds.y1), Point::new(bounds.x0, bounds.y1)].map(|q| inv * q);
    let (mut lo, mut hi) = (corners[0], corners[0]);
    for q in &corners[1..] {
        lo = Point::new(lo.x.min(q.x), lo.y.min(q.y));
        hi = Point::new(hi.x.max(q.x), hi.y.max(q.y));
    }
    let (i0, i1) = ((lo.x / cell).floor() as i64 - 1, (hi.x / cell).ceil() as i64 + 1);
    let (j0, j1) = ((lo.y / cell).floor() as i64 - 1, (hi.y / cell).ceil() as i64 + 1);
    let near = bounds.inflate(cell, cell);
    let center = |i: i64, j: i64| rot * Point::new((i as f64 + 0.5) * cell, (j as f64 + 0.5) * cell);
    let inside = outline.map(|o| Inside::new(o, rot, cell, j0 - 1, j1 + 1));
    // A cell's tone, whether it was read from the art (always without an outline), and from which
    // samples. Clipped to the outline, a cell's tone is that of its samples that show the art; a
    // cell with none takes the tone of all its samples.
    let tone = |i: i64, j: i64| {
        let c = center(i, j);
        let mask = inside.as_ref().and_then(|inside| samples.art_mask(c, cell, rot, inside.mask(i, j)));
        match mask.and_then(|mask| Some((samples.cell_tone_of(c, cell, rot, sc.channel, mask)?, mask))) {
            Some((t, mask)) => (t.clamp(0.0, 1.0), true, mask),
            None => (samples.cell_tone(c, cell, rot, sc.channel).clamp(0.0, 1.0), inside.is_none(), ALL_SAMPLES),
        }
    };
    let hybrid = match screening {
        Screening::Hybrid { min_dot } if shape.takes_hybrid() => Some(min_dot),
        _ => None,
    };
    // Shapes with holes on the cell corners take each corner's tone as the mean of the four cells
    // around it, so the cells sharing a corner cut the same hole: the tones of the grid and a ring
    // of cells around it, row by row.
    let ring = if shape.holes_on_corners() || (hybrid.is_some() && shape.cell_kind().is_some()) {
        let cols = (i1 - i0 + 3) as usize;
        let tones: Vec<(f64, bool, u16)> = (j0 - 1..=j1 + 1).flat_map(|j| (i0 - 1..=i1 + 1).map(move |i| (i, j))).map(|(i, j)| tone(i, j)).collect();
        Some((cols, tones))
    } else {
        None
    };
    let ring_tone = |(cols, tones): &(usize, Vec<(f64, bool, u16)>), i: i64, j: i64| {
        tones.get((j - j0 + 1) as usize * cols + (i - i0 + 1) as usize).copied().unwrap_or((0.0, true, ALL_SAMPLES))
    };
    let mut dots = vec![];
    for j in j0..=j1 {
        for i in i0..=i1 {
            let c = center(i, j);
            if !near.contains(c) {
                continue;
            }
            let (t, corners, mask) = match &ring {
                Some(r) => {
                    let (t, _, mask) = ring_tone(r, i, j);
                    // The corner shared with the cells `di`, `dj` away (each 0 or 1 step on): the
                    // mean of the cells around it read inside the outline, or of all four when
                    // none was, so the white around the art does not lighten an edge corner.
                    let corner = |di: i64, dj: i64| {
                        let (ci, cj) = (i + di, j + dj);
                        let around = [ring_tone(r, ci - 1, cj - 1), ring_tone(r, ci, cj - 1), ring_tone(r, ci - 1, cj), ring_tone(r, ci, cj)];
                        let any_inside = around.iter().any(|a| a.1);
                        let (sum, n) = around.iter().filter(|a| a.1 || !any_inside).fold((0.0, 0u32), |(sum, n), a| (sum + a.0, n + 1));
                        sum / f64::from(n)
                    };
                    (t, [corner(1, 1), corner(0, 1), corner(0, 0), corner(1, 0)], mask)
                }
                None => {
                    let (t, _, mask) = tone(i, j);
                    (t, [t; 4], mask)
                }
            };
            let place = Affine::translate(c.to_vec2()) * rot;
            let (t, corners) = match hybrid {
                Some(min) => match hybrid_tones(shape, t, corners, min, (i, j), sc.channel) {
                    HybridCell::Quarters(kind, quarters) => {
                        dots.push((quartered_dot(kind, quarters, cell).transformed(place), c, mask));
                        continue;
                    }
                    HybridCell::Dot(t, corners) => (t, corners),
                },
                None => {
                    // A corner's tone is the same in the four cells around it, so all of them
                    // close its hole and no seam opens between them.
                    let closed = |t: f64| if t > 1.0 - MIN_TONE { 1.0 } else { t };
                    (closed(t), corners.map(closed))
                }
            };
            // Only the shapes with holes on the corners read the corners' tones.
            let corners = if shape.holes_on_corners() { corners } else { [t; 4] };
            // A light cell gets no dot, but still draws its part of a dark corner around a hole.
            if t < MIN_TONE && !corners.iter().any(|v| shape.corner_has_ink(*v)) {
                continue;
            }
            let t = if t < MIN_TONE { 0.0 } else { t };
            dots.push((shape.path_at(t, corners, cell).transformed(place), c, mask));
        }
    }
    dots
}

/// The boundary of the fill of `bp`, including the implicit closing edge of every filled subpath.
fn outline_segments(bp: &BezPath) -> Boundary {
    let mut closed = BezPath::new();
    for el in bp.elements() {
        if matches!(el, PathEl::MoveTo(_)) && !closed.is_empty() {
            closed.close_path();
        }
        closed.push(*el);
    }
    if !closed.is_empty() {
        closed.close_path();
    }
    Boundary::new(closed.segments().collect())
}

/// Whether the bounds `db` of a dot lie wholly inside or wholly outside the fill, and `None` when the
/// outline's boundary can enter them. Corner tests alone miss enclosed holes and concave cuts.
fn bounds_inside(rule: FillRule, boundary: &Boundary, db: Rect) -> Option<bool> {
    (!boundary.touches(db)).then(|| boundary.fill_contains(rule, db.center()))
}

/// `dots` as one path, clipped to `outline` when given: dots wholly inside it need no clipping, and
/// dots wholly outside it are left out.
fn merged(dots: Vec<PathData>, outline: Option<&(BezPath, FillRule)>) -> PathData {
    let Some((bp, rule)) = outline else {
        return PathData::new(dots.into_iter().flat_map(|p| p.subpaths).collect());
    };
    let boundary = outline_segments(bp);
    let (mut subs, mut edge) = (vec![], vec![]);
    for dot in dots {
        match dot.control_bounds().map_or(Some(true), |db| bounds_inside(*rule, &boundary, db)) {
            Some(true) => subs.extend(dot.subpaths),
            Some(false) => {}
            None => edge.push(dot),
        }
    }
    if !edge.is_empty() {
        let area = PathData::from_bezpath(bp).subpaths.into_iter().map(|sp| PathData::new(vec![sp]));
        let area: Vec<(Option<Rect>, PathData)> = area.map(|path| (path.control_bounds(), path)).collect();
        subs.extend(outline::clip_dots(&edge, |dots| {
            // A subpath away from the dots covers none of them.
            let bounds = dots.control_bounds()?;
            let near = area.iter().filter(|(b, _)| b.is_some_and(|b| outline::touch(b, bounds)));
            let near = PathData::new(near.flat_map(|(_, path)| path.subpaths.iter().cloned()).collect());
            po::try_boolean(dots, FillRule::NonZero, &near, *rule, BoolOp::Intersect, po::DEFAULT_PRECISION).ok()
        }));
    }
    PathData::new(subs)
}

/// The paths of `layers` ([`Halftone::layers`]), each filled with its ink and ids from `id`; CMYK
/// screens (`mono` false) multiply over each other.
pub fn dot_nodes(layers: Vec<(PathData, Color)>, mono: bool, id: &mut dyn FnMut() -> NodeId) -> Vec<Arc<Node>> {
    layers
        .into_iter()
        .map(|(path, ink)| {
            let mut n = Node::path(id(), path, Appearance::basic(Paint::solid(ink), Paint::None, 0.0));
            if !mono {
                n.blend = BlendMode::Multiply;
            }
            Arc::new(n)
        })
        .collect()
}

/// `n` split for its halftone: the object the effect samples (`n` visible, without its Vector
/// Halftone effects, transparency, mask and link) and an empty group for the dots that takes over
/// its identity, transparency, mask, link and slice options for replacement art.
pub fn split(n: &Node) -> (Node, Node) {
    let mut object = n.clone();
    object.appearance.effects.retain(|e| e.id != HALFTONE);
    object.visible = true;
    let mut g = Node::group(n.id, vec![]);
    (g.visible, g.locked) = (n.visible, n.locked);
    g.name = object.name.take();
    g.opacity = std::mem::replace(&mut object.opacity, 1.0);
    g.blend = std::mem::take(&mut object.blend);
    g.isolate = std::mem::take(&mut object.isolate);
    g.extras_mut().mask = object.extras_mut().mask.take();
    g.extras_mut().design_mask_link = object.extras_mut().design_mask_link.take();
    // The group of a graph's copy of a design is still that copy, so its mask follows the graph.
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    crate::reshape::move_attributes(&mut object, &mut g);
    (object, g)
}

/// How far the dots of `n`'s halftone can reach past the art by its settings ([`Halftone::dot_reach`]).
/// Dots of art without an outline can reach farther ([`drawn_reach`]).
pub fn reach(n: &Node) -> f64 {
    Halftone::of(n).map_or(0.0, |h| h.dot_reach())
}

/// How far the dots of `n`'s halftone, drawn in `doc`, can reach past the art: 0 when Clip to Art has an
/// outline to clip them to ([`art_outline`]) and when the art is nothing but white strokes, which make
/// no dots. A brushed stroke counts as white only when its brush draws all of itself in the paint of the
/// stroke ([`draws_whole`]).
pub fn drawn_reach(doc: &Document, n: &Node) -> f64 {
    Halftone::of(n).filter(|h| leaves_dots_free(doc, n, h)).map_or(0.0, |h| h.unclipped_dot_reach())
}

/// The farthest that the dots of `n`'s halftone can reach past the art, without working out the outline
/// of the art.
pub fn most_reach(n: &Node) -> f64 {
    Halftone::of(n).filter(|h| !h.clip || !holds_area(n)).map_or(0.0, |h| h.unclipped_dot_reach())
}

/// Does `h`, the halftone of `n`, make dots that nothing clips: those without Clip to Art, and those of
/// art that has no outline, such as a symbol instance? The white strokes, which are drawn beside the dots,
/// do not count. Brush art with live effects is not measured here and counts as reaching everything.
fn leaves_dots_free(doc: &Document, n: &Node, h: &Halftone) -> bool {
    use vectorcraft_doc::{AppearanceItem, StrokeLayer};

    if holds_area(n) {
        return !h.clip;
    }
    let brushes = vectorcraft_brush::BrushLookup::default();
    let rules = Rules {
        below: h.clip || !h.invert,
        fills_clips: h.invert,
        dot_reach: h.dot_reach(),
        shadows: !h.clip,
        whole: &|s| draws_whole(doc, &brushes, s),
        brush_reach: &vectorcraft_brush::reach,
        symbol_brush_reach: vectorcraft_brush::instance_reach,
        live_brush_reach: &|symbols, n| if crate::draws_live_brush_art(symbols, &brushes, n) { vectorcraft_doc::MAX_COORD } else { 0.0 },
    };
    // Measures a brushed path as a solid stroke because pattern brushes ignore dashes.
    let solid_brush = |path: &PathData, stroke: &StrokeLayer, _: &mut usize| {
        stroke.brush.as_ref()?;
        let stroke = StrokeLayer { brush: None, dash: None, ..stroke.clone() };
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
        Some(vec![Node::path(NodeId(0), path.clone(), appearance)])
    };
    let measure = || {
        let Unstroked { art, shape, .. } = without_white_strokes(doc, vec![split(n).0], &rules);
        !art.is_empty() && (!h.clip || art_outline(doc, shape.as_ref().unwrap_or(&art), &solid_brush).is_none())
    };
    crate::measuring_effects(|| crate::stroke::without_lobe_fallback(measure))
}

/// `b`, the box of the art that `n`'s halftone samples in `doc`, with the room its dots can take past it
/// ([`drawn_reach`]). `b` as it is for an object without a halftone, and when the halftone makes no dots
/// over it ([`Halftone::plan`]).
pub fn with_dot_reach(doc: &Document, n: &Node, b: Rect) -> Rect {
    let makes_dots = Halftone::of(n).is_some_and(|h| h.plan(b).is_some());
    let reach = if makes_dots { drawn_reach(doc, n) } else { 0.0 };
    b.inflate(reach, reach)
}

/// Makes the art of an object with a visible Vector Halftone effect ([`halftone_art`]).
pub type ArtHook = fn(&Document, &Node) -> Option<Node>;

static ART: OnceLock<ArtHook> = OnceLock::new();

/// Register how the art of an object with Vector Halftone is made (the renderer samples it, above
/// this crate; the first registration stays).
pub fn set_art(f: ArtHook) {
    // Already set: the same renderer, registered by another session.
    let _ = ART.set(f);
}

/// The art of `n` with a visible Vector Halftone effect in `d`: the group [`split`] makes, holding
/// the dot paths ([`dot_nodes`], ids `n`'s). `None` without the effect, while nothing is registered
/// ([`set_art`]), and when the art has no area or would take too many cells ([`Halftone::plan`]).
/// The renderer keeps the dots of an object for later, so they are those of the object as it draws,
/// with all its copies, whatever room there is for copies ([`vectorcraft_doc::live::with_copy_room`]).
/// Within a limit on 3D geometry they are made whole too, or not at all once the limit is passed
/// ([`whole_geometry_work`]).
pub fn halftone_art(d: &Document, n: &Node) -> Option<Node> {
    if !has_halftone(n) {
        return None;
    }
    let art = ART.get()?;
    if !spend_geometry_work(0) {
        return None;
    }
    whole_geometry_work(|| vectorcraft_doc::live::without_copy_room(|| art(d, n)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Shape;
    use craft_geom::hit::fill_contains;
    use craft_geom::kurbo::{Line, PathSeg};
    use vectorcraft_doc::Effect;

    /// A black square's samples: `side` points of black from (10, 10), white around it.
    fn black_square(side: f64, h: &Halftone) -> (Samples, Rect) {
        let b = Rect::new(10.0, 10.0, 10.0 + side, 10.0 + side);
        let (region, scale) = h.plan(b).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let mut px = vec![255u8; w * hh * 4];
        for y in 0..hh {
            for x in 0..w {
                let p = Point::new(region.x0 + (x as f64 + 0.5) / scale, region.y0 + (y as f64 + 0.5) / scale);
                if b.contains(p) {
                    px[(y * w + x) * 4..][..3].copy_from_slice(&[200, 0, 0]);
                }
            }
        }
        (Samples::new(px, (w, hh), region, scale, true, h.invert).unwrap(), b)
    }

    pub(super) fn effect(params: Value) -> Node {
        let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        n.appearance.effects.push(Effect { id: HALFTONE.into(), params, visible: true });
        n
    }

    #[test]
    fn a_brushed_line_in_a_dash_gap_keeps_halftone_reach_clipped() {
        use vectorcraft_doc::{AppearanceItem, Dash, NodeKind, StrokeLayer};

        let doc = Document::new(100.0, 100.0);
        let halftone = Effect { id: HALFTONE.into(), params: json!({"clip": true}), visible: true };
        let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        instance.appearance.effects.push(halftone.clone());
        assert_eq!(drawn_reach(&doc, &instance), 2.0 * Halftone::of(&instance).unwrap().cell());

        instance.appearance.effects.clear();
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        stroke.brush = Some("Pattern".into());
        stroke.dash = Some(Dash { pattern: vec![5.0, 50.0], offset: 10.0, ..Dash::default() });
        let path = shapes::line(Point::new(0.0, 20.0), Point::new(20.0, 20.0));
        let line = Node::path(NodeId(2), path, Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() });
        let mut group = Node::group(NodeId(3), vec![Arc::new(instance), Arc::new(line)]);
        group.appearance.effects.push(halftone);
        assert_eq!(drawn_reach(&doc, &group), 0.0);
    }

    /// An opaque white stroke is drawn beside the dots, so a path with nothing else has no dots that could
    /// reach past it. A black stroke makes dots.
    #[test]
    fn a_lone_white_stroke_has_no_dots_to_leave_room_for() {
        let doc = Document::new(100.0, 100.0);
        for (color, reach) in [(Color::WHITE, 0.0), (Color::BLACK, 7.2)] {
            let look = Appearance::basic(Paint::None, Paint::solid(color), 2.0);
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
            n.appearance.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 20, "clip": false}), visible: true });
            assert!((drawn_reach(&doc, &n) - reach).abs() < 1e-9, "{color:?}");
        }
    }

    /// A white stroke whose brush draws in the paint of the stroke makes no dots, like a plain one. Brush art
    /// in its own colors makes dots, whatever the paint of the stroke is.
    #[test]
    fn a_lone_white_brushed_stroke_has_no_dots_when_its_brush_draws_in_its_paint() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, Colorization};

        let mut doc = Document::new(100.0, 100.0);
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)), black);
        let pen = Brush { name: "Pen".into(), kind: BrushKind::Calligraphic(Calligraphic::default()) };
        let marks = Brush { name: "Marks".into(), kind: BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }) };
        vectorcraft_brush::store(&mut doc, &[pen, marks]);
        let rows = [("Pen", Color::WHITE, 0.0), ("Pen", Color::BLACK, 7.2), ("Marks", Color::WHITE, 7.2)];
        for (brush, color, reach) in rows {
            let mut look = Appearance::basic(Paint::None, Paint::solid(color), 2.0);
            for item in &mut look.items {
                if let vectorcraft_doc::AppearanceItem::Stroke(stroke) = item {
                    stroke.brush = Some(brush.into());
                }
            }
            look.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 20, "clip": false}), visible: true });
            let n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
            assert!((drawn_reach(&doc, &n) - reach).abs() < 1e-9, "{brush} {color:?}");
        }
    }

    #[test]
    fn the_effect_is_in_color_effects_with_its_defaults() {
        let info = crate::effect_info(HALFTONE).unwrap();
        assert_eq!(info.menu, ["Effect", "Color Effects"]);
        assert!(!crate::is_geometry(HALFTONE) && !crate::is_raster(HALFTONE) && !crate::is_adjustment(HALFTONE));
        let h = Halftone::of(&effect(info.defaults)).unwrap();
        assert_eq!((h.shape, h.frequency, h.angle, h.mono, h.from_art, h.invert, h.clip), (DotShape::Circle, 20.0, 45.0, true, false, false, true));
        assert_eq!(h.color, Color::BLACK);
    }

    #[test]
    fn round_dots_inside_the_cell_have_four_anchors() {
        for (shape, tone) in [(DotShape::Circle, 0.5), (DotShape::Ellipse, 0.3)] {
            let dot = shape.path(tone, 10.0);
            assert_eq!(dot.subpaths.len(), 1, "{shape:?}");
            let sp = &dot.subpaths[0];
            assert!(sp.closed, "{shape:?}");
            assert_eq!(sp.anchors.len(), 4, "{shape:?}: {:?}", sp.anchors);
        }
    }

    /// Dots whose quadrants meet on the axes have no extra anchors at the joins: a Circle dot small
    /// enough to stay inside its cell has the anchors of its arcs only, all distinct.
    #[test]
    fn dot_quadrants_join_without_extra_anchors() {
        let dot = DotShape::Circle.path(0.2, 10.0);
        let anchors: Vec<Point> = dot.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect();
        assert_eq!(anchors.len(), 4, "{anchors:?}");
        for (i, a) in anchors.iter().enumerate() {
            assert!(anchors[i + 1..].iter().all(|b| a.distance(*b) > 1e-6), "{anchors:?}");
        }
        for shape in [DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for t in [0.2, 0.6, 0.9] {
                for sp in &shape.path(t, 10.0).subpaths {
                    let n = sp.anchors.len();
                    for i in 0..n {
                        let (a, b) = (sp.anchors[i].p, sp.anchors[(i + 1) % n].p);
                        assert!(n < 2 || a.distance(b) > 1e-6, "{shape:?} at {t}: {:?}", sp.anchors);
                    }
                }
            }
        }
    }

    #[test]
    fn zero_tone_quadrant_dots_have_empty_paths() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            assert!(shape.path(0.0, 10.0).is_empty(), "{shape:?}");
        }
    }

    #[test]
    fn values_out_of_range_are_brought_in() {
        let h = Halftone::of(&effect(json!({"frequency": 1e308, "angle": "NaN", "shape": 7, "mode": "CMYK", "color": "nope"}))).unwrap();
        assert_eq!((h.frequency, h.angle, h.shape, h.mono, h.color), (300.0, 45.0, DotShape::Circle, false, Color::BLACK));
        assert_eq!(Halftone::of(&effect(json!({"frequency": -5}))).unwrap().frequency, 1.0);
        let mut hidden = effect(json!({}));
        hidden.appearance.effects[0].visible = false;
        assert!(Halftone::of(&hidden).is_none() && !has_halftone(&hidden));
    }

    #[test]
    fn dots_follow_the_tone_and_the_settings() {
        let h = Halftone::of(&effect(json!({"frequency": 18}))).unwrap();
        let (s, b) = black_square(60.0, &h);
        let (layers, dots) = h.layers(&s, b, None);
        assert_eq!(layers.len(), 1);
        assert!((150..=320).contains(&dots), "{dots}");
        // Inverted, the dark square gets small dots and the white around it full ones.
        let inv = Halftone { invert: true, ..h.clone() };
        let (s2, _) = black_square(60.0, &inv);
        assert!(inv.layers(&s2, b, None).1 > dots);
        // The colour of the art under each dot.
        let art = Halftone { from_art: true, ..h.clone() };
        let (layers, _) = art.layers(&s, b, None);
        assert!(layers.iter().any(|(_, c)| c.to_hex() == "#cc0000"), "{:?}", layers.iter().map(|l| l.1.to_hex()).collect::<Vec<_>>());
        // CMYK screens: one layer per ink with dots (red: magenta and yellow).
        let cmyk = Halftone { mono: false, ..h };
        let one = Samples::new([0u8, 255, 255, 0].repeat(400), (20, 20), Rect::new(0.0, 0.0, 20.0, 20.0), 1.0, false, false).unwrap();
        assert_eq!(cmyk.layers(&one, Rect::new(2.0, 2.0, 18.0, 18.0), None).0.len(), 2);
    }

    /// CMYK screens turn by each ink's angle from the screen angle, the classic ones by default, and
    /// leave out the hidden inks; a mono screen reads neither.
    #[test]
    fn cmyk_screens_turn_by_each_inks_angle_and_leave_out_hidden_inks() {
        let screens = |p: Value| Halftone::from_params(&p).screens().iter().map(|s| (s.channel, s.angle)).collect::<Vec<_>>();
        assert_eq!(screens(json!({"mode": "cmyk", "angle": 45})), vec![(2, 0.0), (1, 75.0), (0, 15.0), (3, 45.0)]);
        let own = json!({"mode": "cmyk", "angle": 10, "cyanAngle": 5, "blackAngle": -20, "magentaVisible": false});
        assert_eq!(screens(own), vec![(2, -35.0), (0, 15.0), (3, -10.0)]);
        let mono = json!({"mode": "mono", "angle": 10, "blackAngle": 30, "blackVisible": false});
        assert_eq!(screens(mono), vec![(0, 10.0)]);
        // Stored CMYK settings with every ink hidden draw all four inks rather than no dots.
        let none = json!({"mode": "cmyk", "angle": 45, "cyanVisible": false, "magentaVisible": false, "yellowVisible": false, "blackVisible": false});
        assert_eq!(screens(none), vec![(2, 0.0), (1, 75.0), (0, 15.0), (3, 45.0)]);
        // Angles whose sum passes the largest number still turn the screen by a finite angle.
        let huge =
            json!({"mode": "cmyk", "angle": f64::MAX, "cyanAngle": f64::MAX, "magentaVisible": false, "yellowVisible": false, "blackVisible": false});
        let turned = screens(huge);
        assert!(turned.len() == 1 && turned[0].1.is_finite(), "{turned:?}");
        // A small ink angle beside a huge screen angle still turns the ink's screen.
        let turns = 12_666_373_951_979_520.0;
        assert_eq!(turns % 360.0, 0.0);
        let beside = |cyan: f64| screens(json!({"mode": "cmyk", "angle": turns, "cyanAngle": cyan}))[2];
        assert_eq!(beside(1.0), (0, 1.0));
        assert_ne!(beside(1.0), beside(0.0));
    }

    /// Is `p` (in cells of side 1) inside the dot `shape` draws for tone `t`?
    fn covers(shape: DotShape, t: f64, p: (f64, f64)) -> bool {
        fill_contains(&shape.path(t, 1.0).to_bezpath(), FillRule::NonZero, Point::new(p.0, p.1))
    }

    #[test]
    fn grid_dots_fill_the_cell_at_full_tone() {
        for name in ["gridDots", "gridDotsAngle"] {
            let Some(Some((shape, _))) = style(name) else { panic!("{name} is not a style") };
            // At 100% the cell's corners are covered, so neighboring cells leave no holes.
            assert!(covers(shape, 1.0, (0.49, 0.49)) && covers(shape, 1.0, (-0.49, 0.49)), "{name}");
            // Below it the corners stay light.
            assert!(!covers(shape, 0.9, (0.49, 0.49)), "{name}");
        }
    }

    #[test]
    fn full_tone_dots_have_exactly_the_cell_corners() {
        let Some(Some((grid_dots, _))) = style("gridDots") else { panic!("gridDots is not a style") };
        let corners = [Point::new(-5.0, -5.0), Point::new(5.0, -5.0), Point::new(5.0, 5.0), Point::new(-5.0, 5.0)];
        for shape in [grid_dots, DotShape::Ellipse, DotShape::Square, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging]
        {
            let dot = shape.path(1.0, 10.0);
            assert_eq!(dot.subpaths.len(), 1, "{shape:?}");
            let sp = &dot.subpaths[0];
            assert!(sp.closed, "{shape:?}");
            let anchors: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
            assert_eq!(anchors.len(), 4, "{shape:?}: {anchors:?}");
            for corner in corners {
                assert!(anchors.contains(&corner), "{shape:?}: {anchors:?}");
            }
        }
    }

    #[test]
    fn styles_set_the_shape_and_angle() {
        let defaults = crate::effect_info(HALFTONE).unwrap().defaults;
        let with = |style: &str| {
            let mut p = defaults.clone();
            p["style"] = json!(style);
            let h = Halftone::of(&effect(p)).unwrap();
            (h.shape, h.angle)
        };
        assert_eq!(with("grid"), (DotShape::Euclidean, 0.0));
        assert_eq!(with("gridAngle"), (DotShape::Euclidean, 45.0));
        assert_eq!(with("gridDots"), (DotShape::Circle, 0.0));
        assert_eq!(with("mergingDots"), (DotShape::Merging, 0.0));
        assert_eq!(with("MergingDotsAngle"), (DotShape::Merging, 45.0));
        assert_eq!(with("gridSquares"), (DotShape::Square, 0.0));
        assert_eq!(with("gridDiamondsAngle"), (DotShape::Diamond, 45.0));
        assert_eq!(with("gridLinesAngle"), (DotShape::Line, 45.0));
        assert_eq!(with("gridChains"), (DotShape::Elliptical, 0.0));
        assert_eq!(with("custom"), (DotShape::Circle, 45.0));
        assert_eq!(with("checker"), (DotShape::Circle, 45.0));
        assert_eq!((style("GRIDDOTS"), style("custom"), style("checker")), (Some(Some((DotShape::Circle, 0.0))), Some(None), None));
        assert_eq!(style("GRIDELLIPSESANGLE"), Some(Some((DotShape::Ellipse, 45.0))));
        // A shape name alone is not a style.
        assert_eq!((style("square"), style("gridSquare"), style("")), (None, None, None));
    }

    /// The Style list offers every dot shape straight and angled, each pair once, under ids no
    /// other style shares in any letter case.
    #[test]
    fn styles_cover_every_shape_straight_and_angled() {
        let shapes = [
            DotShape::Circle,
            DotShape::Ellipse,
            DotShape::Square,
            DotShape::Diamond,
            DotShape::Line,
            DotShape::Euclidean,
            DotShape::Elliptical,
            DotShape::Merging,
        ];
        for shape in shapes {
            for angle in [0.0, 45.0] {
                let named = STYLES.iter().filter(|&&(_, _, s, a)| s == shape && a == angle).count();
                assert_eq!(named, 1, "{shape:?} at {angle}°");
            }
        }
        let mut ids: Vec<String> = STYLES.iter().map(|(id, ..)| id.to_ascii_lowercase()).chain(["custom".into()]).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), STYLES.len() + 1);
        assert_eq!(style_ids("|").split('|').filter_map(style).count(), STYLES.len() + 1, "every listed id is a style");
    }

    #[test]
    fn spot_dots_cover_the_tone() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for k in 1..100 {
                let t = f64::from(k) / 100.0;
                let area = shape.path(t, 2.0).to_bezpath().area().abs() / 4.0;
                assert!((area - t).abs() < 2e-3, "{shape:?} at {t}: {area}");
                let b = shape.path(t, 2.0).control_bounds().unwrap();
                assert!(b.x0 >= -1.0 - 1e-9 && b.x1 <= 1.0 + 1e-9 && b.y0 >= -1.0 - 1e-9 && b.y1 <= 1.0 + 1e-9, "{shape:?} at {t}: {b:?}");
            }
        }
        assert_eq!((DotShape::parse("Euclidean"), DotShape::parse("elliptical")), (Some(DotShape::Euclidean), Some(DotShape::Elliptical)));
        assert_eq!(DotShape::parse("Merging"), Some(DotShape::Merging));
    }

    /// The first point along the ray from `from` in the unit direction `dir`, in a cell of side
    /// one, that the Merging dot for tone `t` leaves light, as a distance, scanning `len` in steps
    /// of a thousandth of the cell; `len` when it stays dark.
    fn merging_light_from(t: f64, from: (f64, f64), dir: (f64, f64), len: f64) -> f64 {
        let path = DotShape::Merging.path(t, 1.0).to_bezpath();
        let steps = (len * 1000.0).ceil() as usize;
        (0..=steps)
            .map(|k| k as f64 / 1000.0)
            .find(|d| !fill_contains(&path, FillRule::NonZero, Point::new(from.0 + dir.0 * d, from.1 + dir.1 * d)))
            .unwrap_or(len)
    }

    #[test]
    fn merging_dots_grow_without_a_jump() {
        // The light between the dot and the middle of the side, and between the dot and the cell
        // corner, shrinks a little at each step of the tone: no seam where the dots touch.
        let diagonal = std::f64::consts::FRAC_1_SQRT_2;
        let gaps = |t: f64| {
            let side = 0.5 - merging_light_from(t, (0.0, 0.0), (1.0, 0.0), 0.5);
            let corner = diagonal - merging_light_from(t, (0.0, 0.0), (diagonal, diagonal), diagonal);
            (side, corner)
        };
        let mut before = gaps(0.30);
        for k in 301..=950 {
            let t = f64::from(k) / 1000.0;
            let now = gaps(t);
            assert!((now.0 - before.0).abs() <= 0.01 && (now.1 - before.1).abs() <= 0.01, "at {t}: {before:?} to {now:?}");
            assert!(now.0 <= before.0 + 1e-3 && now.1 <= before.1 + 1e-3, "the light grows at {t}: {before:?} to {now:?}");
            before = now;
        }
        // The dots touch the middle of each side at π / 4 and the corners stay light until full tone.
        assert!(gaps(0.77).0 > 0.0 && gaps(0.80).0 == 0.0, "{:?} {:?}", gaps(0.77), gaps(0.80));
        assert!(gaps(0.95).1 > 0.0);
    }

    #[test]
    fn merging_dots_join_their_neighbors_along_the_sides_past_touching() {
        let s = DotShape::Merging;
        // Before touching, the dots stand apart; the middle of the side stays light.
        assert!(!covers(s, 0.75, (0.499, 0.0)) && !covers(s, 0.75, (0.499, 0.05)));
        // Past it the dark runs along the side, so the dots on both sides are one region.
        for t in [0.8, 0.9, 0.97] {
            assert!(covers(s, t, (0.499, 0.0)) && covers(s, t, (0.499, 0.05)) && covers(s, t, (0.0, 0.499)), "{t}");
            // The corners stay light: holes with curved sides.
            assert!(!covers(s, t, (0.499, 0.499)), "{t}");
        }
        // A hole's sides bow into it: the edge at the middle of the hole's side reaches further
        // toward the corner than a straight cut between the hole's ends on the cell sides.
        let side_end = merging_light_from(0.9, (0.5 - 1e-4, 0.0), (0.0, 1.0), 0.5);
        let diagonal = std::f64::consts::FRAC_1_SQRT_2;
        let along = merging_light_from(0.9, (0.0, 0.0), (diagonal, diagonal), diagonal);
        assert!(along > (0.5 + side_end) / 2.0 * std::f64::consts::SQRT_2, "{side_end} {along}");
    }

    #[test]
    fn merging_neighbors_of_different_tones_meet_along_their_shared_side() {
        // Two cells side by side across x = 1 (cells of side 2), one at 0.78 and one at 0.79, with
        // the shared corners past touching: each cell cuts its half of the corner holes by the
        // corner's tone, so the dark along the shared side is the same from both cells.
        let (top, bottom) = (0.82, 0.88);
        let left = DotShape::Merging.path_at(0.78, [top, 0.78, 0.78, bottom], 2.0).to_bezpath();
        let right = DotShape::Merging.path_at(0.79, [0.79, top, bottom, 0.79], 2.0).to_bezpath();
        // How far the corner's hole reaches down the shared side, from the corner toward the
        // middle of the side.
        let hole = |path: &BezPath, x: f64, up: f64| {
            (0..1000).map(|k| f64::from(k) / 1000.0).find(|d| fill_contains(path, FillRule::NonZero, Point::new(x, up * (1.0 - d)))).unwrap_or(1.0)
        };
        for up in [1.0, -1.0] {
            let (l, r) = (hole(&left, 1.0 - 1e-4, up), hole(&right, -1.0 + 1e-4, up));
            assert!(l < 0.9 && (l - r).abs() <= 2e-3, "{up}: {l} left, {r} right");
        }
        // Each hole is cut by its corner's own tone: the darker corner's hole is the smaller.
        assert!(hole(&left, 1.0 - 1e-4, -1.0) < hole(&left, 1.0 - 1e-4, 1.0));
    }

    /// A dot's dark runs along its sides only toward the corners past touching; toward the others
    /// it keeps the circle that touches the sides.
    #[test]
    fn merging_dots_join_only_toward_corners_past_touching() {
        let lone = DotShape::Merging.path_at(1.0, [0.25; 4], 2.0);
        assert!(covers_path(&lone, (0.99, 0.0)) && covers_path(&lone, (0.0, -0.99)));
        assert!(!covers_path(&lone, (0.99, 0.3)) && !covers_path(&lone, (-0.9, 0.9)));
        assert!(DotShape::Merging.path_at(0.0, [0.25; 4], 2.0).is_empty());
        // One dark corner: the dark runs along the sides toward it, and only toward it.
        let one = DotShape::Merging.path_at(1.0, [0.9, 0.25, 0.25, 0.25], 2.0);
        assert!(covers_path(&one, (0.99, 0.3)) && covers_path(&one, (0.3, 0.99)));
        assert!(!covers_path(&one, (0.99, -0.3)) && !covers_path(&one, (-0.3, 0.99)));
    }

    /// A black cell in white art has corners at 25%, so the screen draws it as the circle that
    /// touches its sides and leaves out the white cells around it.
    #[test]
    fn a_lone_full_tone_merging_cell_draws_the_touching_circle() {
        // White art 24 points square with one black cell (4 points at 18 lpi) in it.
        let scale = 8.0;
        let n = (24.0 * scale) as usize;
        let mut px = vec![255u8; n * n * 4];
        for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((k % n) as f64 / scale, (k / n) as f64 / scale);
            if (8.0..12.0).contains(&x) && (8.0..12.0).contains(&y) {
                p[..3].fill(0);
            }
        }
        let region = Rect::new(0.0, 0.0, 24.0, 24.0);
        let samples = Samples::new(px, (n, n), region, scale, true, false).unwrap();
        let screen = Screen { paint: Color::BLACK, angle: 0.0, channel: 0 };
        let dots = screen_dots(&samples, region, 4.0, &screen, DotShape::Merging, Screening::Am, None);
        assert_eq!(dots.len(), 1);
        // The circle of radius 2 covers π / 4 of the 16-point cell, the cell's square all of it.
        let area = dots[0].0.to_bezpath().area().abs();
        assert!((area - std::f64::consts::PI * 4.0).abs() < 0.1, "{area}");
    }

    /// A white cell whose corners are dark but not past touching draws nothing, so the screen
    /// leaves it out instead of counting an empty dot.
    #[test]
    fn merging_screens_leave_out_cells_with_nothing_to_draw() {
        // Black art 24 points square with one white cell (4 points at 18 lpi) in it: the white
        // cell's corners and those of the white cells around the art average 0.75.
        let scale = 8.0;
        let n = (24.0 * scale) as usize;
        let mut px = vec![0u8; n * n * 4];
        for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((k % n) as f64 / scale, (k / n) as f64 / scale);
            if (8.0..12.0).contains(&x) && (8.0..12.0).contains(&y) {
                p[..3].fill(255);
            }
        }
        let region = Rect::new(0.0, 0.0, 24.0, 24.0);
        let samples = Samples::new(px, (n, n), region, scale, true, false).unwrap();
        let screen = Screen { paint: Color::BLACK, angle: 0.0, channel: 0 };
        let dots = screen_dots(&samples, region, 4.0, &screen, DotShape::Merging, Screening::Am, None);
        assert!(dots.len() >= 30, "{}", dots.len());
        for (dot, c, _) in &dots {
            assert!(!dot.is_empty(), "an empty dot at {c:?}");
        }
    }

    /// Corner creation and screen retention agree even in the radius table's clamped band.
    #[test]
    fn merging_radius_one_corners_draw_no_ink() {
        for tone in [0.0, TOUCH, TOUCH + 1e-8, 0.7855898, 0.787, 0.9, 1.0] {
            let dot = DotShape::Merging.path_at(0.0, [tone, 0.0, 0.0, 0.0], 2.0);
            let ink = merging_radius(tone) > 1.0;
            assert_eq!(DotShape::Merging.corner_has_ink(tone), ink, "retention at {tone}");
            assert_eq!(!dot.is_empty(), ink, "geometry at {tone}");
        }
    }

    /// Even the first positive-area contours stay outside the touching circle.
    #[test]
    fn merging_corner_contours_stay_outside_the_unit_arc() {
        use craft_geom::kurbo::ParamCurve;
        let touching = DotShape::Merging.path(TOUCH, 2.0).to_bezpath();
        // Find the first small positive contour beyond the radius table's clamped band.
        let (mut lo, mut hi) = (TOUCH, 0.787);
        for _ in 0..50 {
            let mid = (lo + hi) / 2.0;
            if merging_radius(mid) < 1.0 + 1e-6 { lo = mid } else { hi = mid }
        }
        for tone in [(lo + hi) / 2.0, 0.787, 0.9, 1.0] {
            let dot = DotShape::Merging.path_at(0.0, [tone, 0.0, 0.0, 0.0], 2.0);
            // At a fixed height, the touching curve divides the dark corner from the center.
            // No point on that curve may lie inside a corner-only contour.
            for seg in touching.segments() {
                for k in 1..1000 {
                    let p = seg.eval(f64::from(k) / 1000.0);
                    if p.x > 0.0 && p.y > 0.0 {
                        let inward = Point::new(p.x - 1e-8, p.y);
                        assert!(!fill_contains(&dot.to_bezpath(), FillRule::NonZero, inward), "{tone} at {inward:?}");
                    }
                }
            }
            assert!(dot.to_bezpath().area() > 0.0, "{tone}");
        }
    }

    /// Only boxes separated from every boundary can take the containment shortcut.
    #[test]
    fn halftone_containment_requires_no_boundary_inside_the_dot_bounds() {
        let mut outline = shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 12.0)).to_bezpath();
        let inside = Rect::new(1.0, 1.0, 3.0, 3.0);
        let place = |outline: &BezPath, rule, b| bounds_inside(rule, &outline_segments(outline), b);
        for (b, want) in [
            (inside, Some(true)),
            (Rect::new(-3.0, -3.0, -1.0, -1.0), Some(false)),
            (Rect::new(-3.0, 4.0, -1.0, 6.0), Some(false)),
            (Rect::new(13.0, 4.0, 15.0, 6.0), Some(false)),
            (Rect::new(-1.0, 1.0, 1.0, 3.0), None),
            (Rect::new(0.0, 1.0, 2.0, 3.0), None),
        ] {
            assert_eq!(place(&outline, FillRule::NonZero, b), want, "{b:?}");
        }
        // An open triangular hole's closing edge crosses the box although its two explicit
        // sides do not. Fill closes it, and containment must include that boundary too.
        outline.move_to((0.5, 0.5));
        outline.line_to((8.0, 0.5));
        outline.line_to((8.0, 8.0));
        let b = Rect::new(3.0, 2.9, 3.1, 3.4);
        assert_eq!(place(&outline, FillRule::EvenOdd, b), None);
        assert_eq!(place(&BezPath::new(), FillRule::NonZero, inside), Some(false));
        let curved = shapes::ellipse(Rect::new(0.0, 0.0, 12.0, 12.0)).to_bezpath();
        assert_eq!(place(&curved, FillRule::NonZero, Rect::new(8.0, 8.0, 12.0, 12.0)), None);
    }

    /// The dots of an outline of several areas: those inside one stay as they are, those between them
    /// are left out, and those on an edge are clipped.
    #[test]
    fn dots_between_the_areas_of_an_outline_are_left_out() {
        let mut outline = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)).to_bezpath();
        outline.extend(shapes::rectangle(Rect::new(60.0, 0.0, 80.0, 20.0)).to_bezpath());
        let dot = |x: f64| shapes::rectangle(Rect::new(x - 2.0, 8.0, x + 2.0, 12.0));
        let outline = (outline, FillRule::NonZero);
        assert_eq!(merged(vec![dot(10.0), dot(40.0), dot(70.0)], Some(&outline)).subpaths, [dot(10.0).subpaths, dot(70.0).subpaths].concat());
        let clipped = merged(vec![dot(20.0), dot(40.0), dot(60.0)], Some(&outline));
        for (x, covered) in [(19.0, true), (21.0, false), (40.0, false), (59.0, false), (61.0, true)] {
            assert_eq!(covers_path(&clipped, (x, 10.0)), covered, "{x}");
        }
    }

    /// A hole inside one cell survives clipping for every shape and either fill rule.
    #[test]
    fn halftone_clipping_preserves_holes_inside_a_cell() {
        let outer = Rect::new(-4.0, -4.0, 12.0, 12.0);
        let hole = Rect::new(1.2, 1.2, 1.4, 1.4);
        for shape in [
            DotShape::Circle,
            DotShape::Ellipse,
            DotShape::Square,
            DotShape::Diamond,
            DotShape::Line,
            DotShape::Euclidean,
            DotShape::Elliptical,
            DotShape::Merging,
        ] {
            let dot = shape.path(1.0, 4.0).transformed(Affine::translate((2.0, 2.0)));
            for rule in [FillRule::EvenOdd, FillRule::NonZero] {
                let mut outline = shapes::rectangle(outer).to_bezpath();
                let cut = shapes::rectangle(hole).to_bezpath();
                outline.extend(if rule == FillRule::NonZero { cut.reverse_subpaths() } else { cut });
                let clipped = merged(vec![dot.clone()], Some(&(outline, rule)));
                assert!(!covers_path(&clipped, (1.3, 1.3)), "{shape:?} {rule:?}");
                assert!(covers_path(&clipped, (2.0, 2.0)), "{shape:?} {rule:?}");
            }
            assert_eq!(merged(vec![dot.clone()], None), dot, "no clip");
        }
    }

    #[test]
    fn a_light_merging_cell_darkens_its_part_of_a_dark_corner() {
        // A cell lighter than touching keeps its own dot and still draws the dark along its sides
        // toward a corner past touching, apart from the dot.
        let dot = DotShape::Merging.path_at(0.3, [0.9, 0.3, 0.3, 0.3], 2.0);
        assert!(covers_path(&dot, (0.999, 0.3)) && covers_path(&dot, (0.3, 0.999)) && covers_path(&dot, (0.1, 0.1)));
        // Between the dot and that dark, and in the corner's hole, it stays light.
        assert!(!covers_path(&dot, (0.7, 0.0)) && !covers_path(&dot, (0.99, 0.99)));
        // The other corners are light along the sides.
        assert!(!covers_path(&dot, (-0.999, 0.3)) && !covers_path(&dot, (0.999, -0.3)));
        // Below the lightest dot it is the dark at the corner alone.
        let corner_only = DotShape::Merging.path_at(0.0, [0.9, 0.0, 0.0, 0.0], 2.0);
        assert!(covers_path(&corner_only, (0.999, 0.3)) && !covers_path(&corner_only, (0.0, 0.0)));
    }

    #[test]
    fn a_dark_merging_cell_keeps_the_holes_of_lighter_corners() {
        // A full-tone cell beside lighter ones is not the whole square: each corner keeps its part
        // of the shared hole, the smaller the darker the corner.
        let dot = DotShape::Merging.path_at(1.0, [0.9, 0.95, 1.0, 0.8], 2.0);
        assert!(!covers_path(&dot, (0.99, 0.99)) && !covers_path(&dot, (-0.99, 0.99)) && !covers_path(&dot, (0.99, -0.99)));
        assert!(covers_path(&dot, (-0.999, -0.999)) && covers_path(&dot, (0.0, 0.0)));
        // A corner no darker than touching leaves its quarter the circle that touches the sides.
        let at_touch = DotShape::Merging.path_at(TOUCH, [TOUCH, 0.9, 0.9, 0.9], 2.0);
        assert!(covers_path(&at_touch, (0.9, 0.0)) && !covers_path(&at_touch, (0.999, 0.1)) && covers_path(&at_touch, (-0.999, 0.1)));
    }

    #[test]
    fn round_and_diamond_dots_stay_in_their_cell_and_fill_it_at_full_tone() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond] {
            for t in [0.2, 0.6, 0.85, 0.97] {
                // The dot never reaches into a neighbor's cell, so dots of different tones meet
                // along the shared side instead of overlapping into notches.
                let b = shape.path(t, 2.0).control_bounds().unwrap();
                assert!(b.x0 >= -1.0 - 1e-9 && b.x1 <= 1.0 + 1e-9 && b.y0 >= -1.0 - 1e-9 && b.y1 <= 1.0 + 1e-9, "{shape:?} at {t}: {b:?}");
                // What it covers of the cell is the tone.
                let area = shape.path(t, 2.0).to_bezpath().area().abs() / 4.0;
                assert!((area - t).abs() < 2e-3, "{shape:?} at {t}: {area}");
            }
            // Full tone is the whole cell, its corners included.
            assert!(covers(shape, 1.0, (0.49, 0.49)) && covers(shape, 1.0, (-0.49, 0.49)), "{shape:?}");
            assert!(!covers(shape, 0.9, (0.499, 0.499)), "{shape:?}");
        }
    }

    #[test]
    fn a_dot_inside_its_cell_is_four_curves() {
        for shape in [DotShape::Circle, DotShape::Ellipse] {
            let bp = shape.path(0.2, 10.0).to_bezpath();
            let curves = bp.elements().iter().filter(|el| matches!(el, PathEl::CurveTo(..))).count();
            let lines = bp.elements().iter().filter(|el| matches!(el, PathEl::LineTo(..))).count();
            assert_eq!((curves, lines), (4, 0), "{shape:?}: {:?}", bp.elements());
        }
    }

    #[test]
    fn dot_quadrants_join_without_a_repeated_anchor() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for t in [0.2, 0.45, 0.55, 0.6, 0.85] {
                for sp in &shape.path(t, 10.0).subpaths {
                    let n = sp.anchors.len();
                    for i in 0..n {
                        let (a, b) = (sp.anchors[i].p, sp.anchors[(i + 1) % n].p);
                        assert!(a.distance(b) > 1e-6, "{shape:?} at {t}: {:?}", sp.anchors);
                    }
                }
            }
        }
    }

    #[test]
    fn euclidean_dots_meet_corner_to_corner_at_half() {
        let s = DotShape::Euclidean;
        // Round dots apart from their neighbors below half.
        assert!(!covers(s, 0.45, (0.49, 0.0)) && !covers(s, 0.45, (0.0, 0.49)) && covers(s, 0.45, (0.3, 0.0)));
        // At half the dot is the diamond reaching the middle of each side: a checkerboard.
        for p in [(0.49, 0.0), (-0.49, 0.0), (0.0, 0.49), (0.0, -0.49)] {
            assert!(covers(s, 0.5, p), "{p:?}");
        }
        assert!(!covers(s, 0.5, (0.26, 0.26)) && covers(s, 0.5, (0.24, 0.24)));
        // Past half the light becomes round holes at the corners.
        assert!(covers(s, 0.55, (0.0, 0.499)) && covers(s, 0.55, (0.499, 0.0)) && !covers(s, 0.55, (0.49, 0.49)));
        assert!(covers(s, 0.99, (0.3, 0.3)));
    }

    /// The direction `c` leaves its start in and the one it arrives at its end in, from its first
    /// and last handles that are apart from the end points.
    fn end_directions(c: CubicBez) -> (craft_geom::Vec2, craft_geom::Vec2) {
        let first = [c.p1, c.p2, c.p3].into_iter().find(|p| p.distance(c.p0) > 1e-9).map_or(craft_geom::Vec2::ZERO, |p| p - c.p0);
        let last = [c.p2, c.p1, c.p0].into_iter().find(|p| p.distance(c.p3) > 1e-9).map_or(craft_geom::Vec2::ZERO, |p| c.p3 - p);
        (first.normalize(), last.normalize())
    }

    /// The angle in degrees by which each closed contour of `path` turns at its sharpest anchor.
    fn sharpest_turn(path: &BezPath) -> f64 {
        turns_where(path, |_| true).into_iter().fold(0.0, f64::max)
    }

    /// The angles in degrees by which the closed contours of `path` turn at the anchors for which
    /// `keep` holds.
    fn turns_where(path: &BezPath, keep: impl Fn(Point) -> bool) -> Vec<f64> {
        let mut contours: Vec<Vec<CubicBez>> = vec![];
        let (mut start, mut at) = (Point::ZERO, Point::ZERO);
        for el in path.elements() {
            let c = match *el {
                PathEl::MoveTo(p) => {
                    contours.push(vec![]);
                    (start, at) = (p, p);
                    continue;
                }
                PathEl::LineTo(p) => segment(at, p),
                PathEl::QuadTo(p1, p2) => craft_geom::kurbo::QuadBez::new(at, p1, p2).raise(),
                PathEl::CurveTo(p1, p2, p3) => CubicBez::new(at, p1, p2, p3),
                PathEl::ClosePath => segment(at, start),
            };
            at = c.p3;
            if let Some(contour) = contours.last_mut()
                && c.p0.distance(c.p3) > 1e-12
            {
                contour.push(c);
            }
        }
        let mut turns = vec![];
        for contour in &contours {
            for (k, a) in contour.iter().enumerate() {
                let b = contour[(k + 1) % contour.len()];
                if keep(a.p3) {
                    let (out, into) = (end_directions(*a).1, end_directions(b).0);
                    turns.push(out.dot(into).clamp(-1.0, 1.0).acos().to_degrees());
                }
            }
        }
        turns
    }

    #[test]
    fn euclidean_dots_round_into_squares_without_corners_until_half() {
        use craft_geom::kurbo::ParamCurveArclen;
        // From round dots (below 39.3%) through rounded squares to the square that meets its
        // neighbors' corners at half, the outline turns smoothly at every anchor: no flat cuts the
        // round part, and no round part ends at a corner on a flat side.
        for t in [0.2, 0.41, 0.44, 0.47, 0.495] {
            let dot = DotShape::Euclidean.path(t, 2.0).to_bezpath();
            assert!(dot.segments().count() >= 4, "at {t}: {dot:?}");
            let turn = sharpest_turn(&dot);
            assert!(turn < 0.5, "at {t}: a corner of {turn}°");
        }
        // At half the dot is the diamond: its only corners are the four that meet the neighbors.
        let half = DotShape::Euclidean.path(0.5, 2.0).to_bezpath();
        assert!((sharpest_turn(&half) - 90.0).abs() < 1e-6);
        assert_eq!(half.segments().filter(|s| s.arclen(1e-9) > 1e-9).count(), 4, "{half:?}");
    }

    #[test]
    fn euclidean_holes_past_half_are_rounded_squares_too() {
        // Past half the light holes on the corners take the dots' shapes: inside the cell their
        // outlines turn smoothly, and where a hole meets the cell's side it is square to it, as a
        // rounded tip is (a straight-sided diamond would meet it at 45°).
        let on_edge = |v: f64| (v.abs() - 1.0).abs() < 1e-9;
        for t in [0.51, 0.53, 0.56, 0.59] {
            let cell = DotShape::Euclidean.path(t, 2.0).to_bezpath();
            let inside = turns_where(&cell, |p| !on_edge(p.x) && !on_edge(p.y));
            let sides = turns_where(&cell, |p| on_edge(p.x) != on_edge(p.y));
            assert!(!inside.is_empty() && inside.iter().all(|a| *a < 0.5), "at {t}: {inside:?} inside the cell");
            assert_eq!(sides.len(), 8, "at {t}: {sides:?}");
            for a in &sides {
                assert!((a - 90.0).abs() < 0.5, "at {t}: {sides:?} on the sides");
            }
            // Each hole still reaches the cell's corner.
            assert!(!covers(DotShape::Euclidean, t, (0.499, 0.499)), "at {t}");
        }
    }

    #[test]
    fn euclidean_quadrants_are_rounded_squares_inside_the_diamond() {
        use craft_geom::kurbo::ParamCurve;
        // Just short of the diamond the roundings are kept, so the curve still starts and ends on
        // the axes.
        let near = euclidean_quadrant(1.0 - 1e-13);
        let (tip, top) = (near.first().map_or(Point::ZERO, |c| c.p0), near.last().map_or(Point::ZERO, |c| c.p3));
        assert!(tip.y.abs() < 1e-15 && top.x.abs() < 1e-15 && tip.x < 1.0 && top.y < 1.0, "{near:?}");
        for s in [0.3, std::f64::consts::FRAC_1_SQRT_2, 0.75, 0.9, 0.99, 1.0 - 1e-8, 1.0] {
            let q = euclidean_quadrant(s);
            let (first, last) = (q.first().copied().unwrap(), q.last().copied().unwrap());
            // It runs from the x axis at `s` to the y axis at `s`.
            assert!(first.p0.distance(Point::new(s, 0.0)) < 1e-12 && last.p3.distance(Point::new(0.0, s)) < 1e-12, "{s}: {q:?}");
            // It stays inside the diamond, and touches it once it is wider than the circle that
            // fits inside it.
            let reach = q.iter().flat_map(|c| (0..=20).map(move |k| c.eval(f64::from(k) / 20.0))).map(|p| p.x + p.y).fold(0.0, f64::max);
            assert!(reach <= 1.0 + 1e-9, "{s}: {reach}");
            if s >= std::f64::consts::FRAC_1_SQRT_2 {
                assert!(reach > 1.0 - 1e-3, "{s}: {reach}");
            }
            // Its pieces join without a corner.
            for w in q.windows(2) {
                let (out, into) = (end_directions(w[0]).1, end_directions(w[1]).0);
                assert!(out.dot(into) > 1.0 - 1e-9, "{s}: {:?} then {:?}", w[0], w[1]);
            }
            if s < 1.0 {
                // Round on the axes: it leaves the x axis straight up and meets the y axis level.
                let (up, level) = (end_directions(first).0, end_directions(last).1);
                assert!(up.x.abs() < 1e-9 && up.y > 0.0 && level.y.abs() < 1e-9 && level.x < 0.0, "{s}: {up:?} {level:?}");
            }
        }
        // Larger sizes cover more, so the table of sizes per tone can be searched.
        let areas: Vec<f64> = (0..=20).map(|k| curves_area(&euclidean_quadrant(f64::from(k) / 20.0))).collect();
        assert_eq!(areas.len(), 21);
        for w in areas.windows(2) {
            assert!(w[1] > w[0], "{areas:?}");
        }
        assert!((curves_area(&euclidean_quadrant(1.0)) - 0.5).abs() < 1e-12);
        // Where the circle turns into the rounded square the coverage goes on growing without a
        // step.
        let cut = std::f64::consts::FRAC_1_SQRT_2;
        let (below, above) = (curves_area(&euclidean_quadrant(cut - 1e-9)), curves_area(&euclidean_quadrant(cut + 1e-9)));
        assert!(above > below && above - below < 1e-8, "{below} then {above}");
    }

    /// Samples of a ramp across x, from tone `from` at the left of `w` points to `to` at the right,
    /// over a `w` × 24 point region, and bounds inside it.
    pub(super) fn ramp(w: f64, from: f64, to: f64) -> (Samples, Rect) {
        let scale = 8.0;
        let (pw, ph) = ((w * scale) as usize, (24.0 * scale) as usize);
        let mut px = vec![255u8; pw * ph * 4];
        for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let tone = from + (to - from) * ((k % pw) as f64 + 0.5) / pw as f64;
            p[..3].fill(((1.0 - tone) * 255.0).round() as u8);
        }
        let region = Rect::new(0.0, 0.0, w, 24.0);
        (Samples::new(px, (pw, ph), region, scale, true, false).unwrap(), region.inset(-4.0))
    }

    /// How far from `v` along the cell side running down from it the dark starts, just left (`dx`
    /// negative) or right of the side; `None` when it stays light over the part of the side that
    /// belongs to the corner (three eighths of the side, short of where an Elliptical dot bridges
    /// to the next cell).
    fn dark_from(path: &BezPath, v: Point, dx: f64, cell: f64) -> Option<f64> {
        (1..300).map(|k| k as f64 / 800.0 * cell).find(|s| fill_contains(path, FillRule::NonZero, Point::new(v.x + dx, v.y + s)))
    }

    #[test]
    fn corner_holes_are_whole_across_a_tone_ramp() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let h = Halftone::of(&effect(json!({"frequency": 18, "angle": 0, "shape": format!("{shape:?}")}))).unwrap();
            let cell = h.cell();
            // Cells on the ramp differ in tone by about 0.1, from light dots to nearly solid (Merging:
            // by about 0.03 from 0.6, as its holes open only past π / 4).
            let (s, b) = if shape == DotShape::Merging { ramp(48.0, 0.6, 1.0) } else { ramp(48.0, 0.2, 1.0) };
            let (layers, _) = h.layers(&s, b, None);
            let path = layers[0].0.to_bezpath();
            let mut holes = 0;
            for i in 2..12 {
                let v = Point::new(f64::from(i) * cell, 3.0 * cell);
                // Each hole is cut by its corner's tone on both sides of the side between two
                // cells of different tones: no step where the parts meet.
                let (left, right) = (dark_from(&path, v, -1e-3, cell), dark_from(&path, v, 1e-3, cell));
                if let (Some(l), Some(r)) = (left, right) {
                    holes += 1;
                    assert!((l - r).abs() <= cell / 400.0, "{shape:?} at x = {}: {l} left, {r} right", v.x);
                } else {
                    assert_eq!(left, right, "{shape:?} at x = {}: dark on one side only", v.x);
                }
            }
            assert!(holes >= 3, "{shape:?}: {holes} holes");
        }
    }

    #[test]
    fn a_cell_below_half_darkens_its_part_of_a_dark_corner() {
        // A light cell (below half, even below the lightest dot) whose corner is past half draws the
        // dark around that corner's hole, and its dot apart from it.
        for t in [0.0, 0.3] {
            let dot = DotShape::Euclidean.path_at(t, [0.9, t, t, t], 2.0);
            assert!(covers_path(&dot, (0.9, 0.5)) && covers_path(&dot, (0.5, 0.9)), "{t}: {:?}", dot);
            // The corner's hole stays light, and so does the rest of the half-tone diamond.
            assert!(!covers_path(&dot, (0.97, 0.97)) && !covers_path(&dot, (0.48, 0.48)), "{t}");
            assert_eq!(covers_path(&dot, (0.1, 0.1)), t > 0.0, "{t}");
            // The other corners are light.
            assert!(!covers_path(&dot, (-0.9, 0.5)) && !covers_path(&dot, (0.5, -0.9)), "{t}");
        }
        // A dark cell whose corner is light leaves that whole quarter of the corner's diamond light.
        let dot = DotShape::Euclidean.path_at(0.7, [0.4, 0.7, 0.7, 0.7], 2.0);
        assert!(!covers_path(&dot, (0.9, 0.5)) && !covers_path(&dot, (0.55, 0.55)) && covers_path(&dot, (-0.95, 0.3)));
    }

    /// The signed areas of the subpaths of `path`, the dark ones positive: its outlines and, below
    /// zero, its light holes.
    fn part_areas(path: &PathData) -> Vec<f64> {
        let sign = path.to_bezpath().area().signum();
        path.subpaths.iter().map(|s| s.area() * sign).collect()
    }

    /// The dark area a Euclidean or Elliptical cell of half side `h` is made to cover: its dot (at
    /// most the half-tone one) and the part of each corner past half.
    fn spot_fill(t: f64, corners: [f64; 4], h: f64) -> f64 {
        (4.0 * t.min(0.5) + corners.iter().map(|c| (c - 0.5).max(0.0)).sum::<f64>()) * h * h
    }

    /// Check that `path`, the `kind` cell of half side `h` for `t` and `corners`, covers the area
    /// it is made to, that it is dark where its dot or the dark of a corner is and nowhere twice,
    /// that no outline overlaps another, and that no straight edge is drawn over another.
    fn check_spot_cell(path: &PathData, t: f64, corners: [f64; 4], h: f64, kind: SpotKind) {
        let what = format!("{t} {corners:?} in {h}");
        let (areas, fill) = (part_areas(path), spot_fill(t, corners, h));
        let total: f64 = areas.iter().sum();
        assert!((total - fill).abs() < 1e-3 * h * h, "{what}: parts {areas:?} for a fill of {fill}");
        // Outlines that overlapped would need more light taken out than lies inside them: the only
        // light a cell can enclose is what its dot leaves of the half-tone dot.
        let light: f64 = -areas.iter().filter(|a| **a < 0.0).sum::<f64>();
        assert!(light <= (2.0 - 4.0 * t.min(0.5)) * h * h + 1e-3 * h * h && (t > 0.0 || light == 0.0), "{what}: {areas:?}");
        let dot_at = |u: f64, p: Point| u > 0.0 && fill_contains(&four_quadrants(&spot_quadrant(u, h, kind)), FillRule::NonZero, p);
        let outline = path.to_bezpath();
        let sign = outline.area().signum() as i32;
        for i in 0..121 {
            let p = Point::new((f64::from(i % 11) + 0.37) / 11.0 * 2.0 * h - h, (f64::from(i / 11) + 0.61) / 11.0 * 2.0 * h - h);
            let (c, v) = match (p.x > 0.0, p.y > 0.0) {
                (true, true) => (corners[0], Point::new(h, h)),
                (false, true) => (corners[1], Point::new(-h, h)),
                (false, false) => (corners[2], Point::new(-h, -h)),
                (true, false) => (corners[3], Point::new(h, -h)),
            };
            let dark = dot_at(t.min(0.5), p) || (c > 0.5 && !dot_at(0.5, p) && !dot_at(1.0 - c, (p - v).to_point()));
            assert_eq!(outline.winding(p) * sign, i32::from(dark), "{what} at {p:?}");
        }
        assert_eq!(retraced(&outline, 1e-6 * h), None, "{what}");
    }

    /// Two straight edges of `path` that overlap by more than `tol`, including cubics whose control points are within `tol` of their chord.
    fn retraced(path: &BezPath, tol: f64) -> Option<(Line, Line)> {
        use craft_geom::kurbo::ParamCurveNearest;

        let lines: Vec<Line> = path
            .segments()
            .filter_map(|s| match s {
                PathSeg::Line(l) if l.length() > tol => Some(l),
                PathSeg::Cubic(c) => {
                    let chord = Line::new(c.p0, c.p3);
                    (chord.length() > tol && [c.p1, c.p2].into_iter().all(|p| chord.nearest(p, tol).distance_sq <= tol * tol)).then_some(chord)
                }
                _ => None,
            })
            .collect();
        let shared = |a: &Line, b: &Line| {
            let along = (a.p1 - a.p0).normalize();
            let (from, to) = (b.p0 - a.p0, b.p1 - a.p0);
            let (x0, x1) = (along.dot(from), along.dot(to));
            from.cross(along).abs() < tol && to.cross(along).abs() < tol && x0.max(x1).min(a.length()) - x0.min(x1).max(0.0) > tol
        };
        lines.iter().enumerate().flat_map(|(i, a)| lines.iter().skip(i + 1).map(move |b| (*a, *b))).find(|(a, b)| shared(a, b))
    }

    #[test]
    fn mixed_spot_cells_join_the_dot_and_the_corners_it_meets() {
        let h = 2.0;
        for (shape, kind) in [(DotShape::Euclidean, SpotKind::Euclidean), (DotShape::Elliptical, SpotKind::Elliptical)] {
            // No dot, and a dot apart from the dark corner, leave the corner a part of its own; a
            // dot that lies along the dark corner's edge, the half-tone dot too, is one with it.
            for (t, corners, parts) in [
                (0.0, [0.9, 0.0, 0.0, 0.0], 1),
                (0.2, [0.9, 0.2, 0.2, 0.2], 2),
                (0.48, [0.9, 0.3, 0.3, 0.3], 1),
                (0.5, [0.9, 0.3, 0.3, 0.3], 1),
                (0.5, [0.8, 0.6, 0.4, 0.9], 1),
            ] {
                let path = shape.path_at(t, corners, 2.0 * h);
                check_spot_cell(&path, t, corners, h, kind);
                let areas = part_areas(&path);
                assert_eq!(areas.len(), parts, "{shape:?} {t} {corners:?}: {areas:?}");
            }
        }
    }

    #[test]
    fn elliptical_quadrant_stays_inside_the_cut_near_tangency() {
        use craft_geom::kurbo::ParamCurve;
        let (m, c) = ELLIPTICAL_CUT;
        let tangent_width = c / m.hypot(ELLIPTICAL_RATIO);
        for clearance in [1e-6, 1e-7, 0.0] {
            let width = tangent_width * (1.0 - clearance);
            for curve in elliptical_quadrant(width) {
                for k in 0..=1024 {
                    let p = curve.eval(f64::from(k) / 1024.0);
                    assert!(p.y <= SpotKind::Elliptical.cut_y(p.x) + SAME_POINT, "width {width}: {p:?} lies past the cut line");
                }
            }
        }
    }

    #[test]
    fn spot_cells_of_any_tones_cover_their_tone_once() {
        for (shape, kind) in [(DotShape::Euclidean, SpotKind::Euclidean), (DotShape::Elliptical, SpotKind::Elliptical)] {
            for (t, corners) in [
                // Full corners beside light ones, and all light or all dark ones.
                (0.5, [1.0, 0.4, 0.4, 0.4]),
                (0.3, [1.0, 1.0, 0.0, 1.0]),
                (0.8, [0.5; 4]),
                (0.0, [0.9; 4]),
                // The dot's edge and the light hole's end at the same points of the cut line.
                (0.4375, [0.5625, 0.0, 0.0, 0.0]),
                // Nearer and nearer to half, past the tones taken as half.
                (0.5 - 2e-6, [0.5 + 2e-6, 0.9, 0.3, 0.5 + 2e-6]),
                (0.5 - 1e-9, [0.5 + 1e-9, 0.9, 0.3, 0.5 + 1e-9]),
                (0.0, [0.5 + 2.2e-11, 0.9, 0.0, 0.0]),
            ] {
                check_spot_cell(&shape.path_at(t, corners, 4.0), t, corners, 2.0, kind);
            }
        }
        // A fixed sequence of tones and cell sizes, so a failure repeats.
        let mut seed = 19131_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 40) as f64 / (1_u64 << 24) as f64
        };
        for k in 0..400 {
            let (shape, kind) = if k % 2 == 0 { (DotShape::Euclidean, SpotKind::Euclidean) } else { (DotShape::Elliptical, SpotKind::Elliptical) };
            let (t, h) = (next(), 0.1 + next() * 20.0);
            let corners = [0.5 + next() * 0.5, next(), next(), next()];
            check_spot_cell(&shape.path_at(t, corners, 2.0 * h), t, corners, h, kind);
        }
    }

    #[test]
    fn a_corner_barely_past_half_tone_keeps_its_ink() {
        let h = 2.0;
        for (shape, kind) in [(DotShape::Euclidean, SpotKind::Euclidean), (DotShape::Elliptical, SpotKind::Elliptical)] {
            // One byte step past half over the 36 samples of a small cell, and a little more.
            for (t, past) in [(0.3, 1.0 / 9180.0), (0.3, 5e-4), (0.49, 1.0 / 9180.0), (0.5, 5e-4)] {
                let area = |corner: f64| part_areas(&shape.path_at(t, [corner, 0.3, 0.3, 0.3], 2.0 * h)).iter().sum::<f64>();
                // The corner's ink is what its light hole leaves of a quarter of the half-tone dot.
                let quarter = |u: f64| curves_area(&spot_quadrant(u, h, kind));
                let (ink, made) = (area(0.5 + past) - area(0.3), quarter(0.5) - quarter(0.5 - past));
                assert!(made > 0.0 && (ink - made).abs() < 1e-3 * made, "{shape:?} {t}, {past}: ink {ink} of {made}");
            }
        }
    }

    #[test]
    fn a_tone_within_rounding_of_half_is_half() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical] {
            let cell = |t: f64, corner: f64| shape.path_at(t, [corner, 0.3, 0.3, 0.3], 4.0);
            assert_eq!(cell(0.3, 0.5 + 1e-7), cell(0.3, 0.5), "{shape:?}");
            assert_eq!(cell(0.5 - 1e-7, 0.9), cell(0.5, 0.9), "{shape:?}");
            assert_ne!(cell(0.3, 0.5 + 2e-6), cell(0.3, 0.5), "{shape:?}");
            // A cell without a dot is kept for a corner only when the corner draws some dark.
            for (corner, ink) in [(0.5, false), (0.5 + 1e-7, false), (0.5 + 2e-6, true)] {
                let drawn = part_areas(&shape.path_at(0.0, [corner, 0.0, 0.0, 0.0], 4.0)).iter().sum::<f64>() > 1e-9;
                assert_eq!((shape.corner_has_ink(corner), drawn), (ink, ink), "{shape:?} at {corner}");
            }
        }
    }

    #[test]
    fn the_cut_line_takes_the_straight_edge_before_a_rounding_beside_it() {
        // A rounding too small to tell from the cut line, then the edge on the line.
        let at = |x: f64| Point::new(x, 1.0 - x);
        let rounding = CubicBez::new(Point::new(1.0 - 5e-10, 0.0), Point::new(1.0 - 5e-10, 1e-9), at(1.0 - 2e-9), at(1.0 - 2e-9));
        let edge = segment(at(1.0 - 2e-9), at(0.25));
        let (rest, cut) = off_cut(vec![rounding, edge], SpotKind::Euclidean);
        assert_eq!((rest, cut), (vec![rounding], (0.25, 1.0 - 2e-9)));
    }

    #[test]
    fn light_corners_side_by_side_leave_no_line_between_them() {
        // The Elliptical holes of two light corners share part of the cell's middle line above the
        // half-tone dot: the outline goes round them together, not up that line and back.
        let h = 2.0;
        let outline = DotShape::Elliptical.path_at(0.7, [0.4, 0.4, 0.7, 0.7], 2.0 * h).to_bezpath();
        assert_eq!(retraced(&outline, 1e-6 * h), None);
        let dot = outline.bounding_box();
        let half = DotShape::Elliptical.path_at(0.5, [0.5; 4], 2.0 * h).to_bezpath().bounding_box();
        assert!((dot.y1 - half.y1).abs() < 1e-6 * h && dot.y0 < half.y0, "{dot:?}, half-tone {half:?}");
    }

    #[test]
    fn mixed_merging_cells_have_no_overlapping_parts() {
        for (t, corners) in [(0.5, [0.95, 0.5, 0.5, 0.9]), (0.0, [0.9, 0.0, 0.0, 0.0])] {
            let path = DotShape::Merging.path_at(t, corners, 2.0);
            let filled = dark_in(&path, Rect::new(-1.0, -1.0, 1.0, 1.0));
            let areas = part_areas(&path);
            let total: f64 = areas.iter().map(|a| a.abs()).sum();
            assert!(filled > 0.0 && (total - filled).abs() < 1e-3, "{t} {corners:?}: parts {areas:?} for a fill of {filled}");
        }
    }

    fn covers_path(path: &PathData, p: (f64, f64)) -> bool {
        fill_contains(&path.to_bezpath(), FillRule::NonZero, Point::new(p.0, p.1))
    }

    #[test]
    fn elliptical_dots_join_along_their_length_then_their_width() {
        let s = DotShape::Elliptical;
        // Below 40% the dots stand apart.
        assert!(!covers(s, 0.38, (0.495, 0.0)) && !covers(s, 0.38, (0.0, 0.45)));
        // From 40% they reach their neighbors along x, making chains, but not along y.
        assert!(covers(s, 0.42, (0.495, 0.0)) && !covers(s, 0.42, (0.0, 0.45)));
        // The chains are bridges as tall as the tone allows across the shared side, not single
        // points: off the axis on the side x = 0.5, and on the cell's other side by symmetry.
        assert!(covers(s, 0.46, (0.499, 0.03)) && covers(s, 0.46, (-0.499, -0.03)) && !covers(s, 0.46, (0.499, 0.2)));
        assert!(covers(s, 0.5, (0.499, 0.12)) && !covers(s, 0.5, (0.499, 0.13)) && !covers(s, 0.5, (0.0, 0.49)));
        // Up to 60% the light still runs along the top edge between the corner holes.
        assert!(!covers(s, 0.55, (0.02, 0.499)) && covers(s, 0.55, (0.0, 0.3)));
        // Past 60% the dark joins across the top edge too, leaving elongated holes.
        assert!(covers(s, 0.65, (0.02, 0.499)) && covers(s, 0.65, (0.495, 0.0)) && !covers(s, 0.65, (0.49, 0.49)));
        // The holes are longer along x than along y.
        assert!(!covers(s, 0.8, (0.3, 0.49)) && covers(s, 0.8, (0.49, 0.3)), "ratio {ELLIPTICAL_RATIO}");
        // Today's Ellipse stays as it was: an ellipse 1.69 times as wide as tall.
        let b = DotShape::Ellipse.path(0.3, 1.0).control_bounds().unwrap();
        assert!((b.width() / b.height() - 1.69).abs() < 1e-6, "{b:?}");
    }

    /// Samples of the art at tone `tone` on white where `art` holds, over the region `h` plans for
    /// `bounds`.
    pub(super) fn flat_art(bounds: Rect, tone: f64, h: &Halftone, art: impl Fn(Point) -> bool) -> Samples {
        let (region, scale) = h.plan(bounds).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let mut px = vec![255u8; w * hh * 4];
        let v = ((1.0 - tone) * 255.0).round() as u8;
        for y in 0..hh {
            for x in 0..w {
                if art(Point::new(region.x0 + (x as f64 + 0.5) / scale, region.y0 + (y as f64 + 0.5) / scale)) {
                    px[(y * w + x) * 4..][..3].fill(v);
                }
            }
        }
        Samples::new(px, (w, hh), region, scale, true, h.invert).unwrap()
    }

    /// The area of `path` inside `window`.
    pub(super) fn dark_in(path: &PathData, window: Rect) -> f64 {
        dark_within(path, &shapes::rectangle(window))
    }

    /// The area of `path` inside the closed path `window`.
    pub(super) fn dark_within(path: &PathData, window: &PathData) -> f64 {
        po::boolean(path, FillRule::NonZero, window, FillRule::NonZero, BoolOp::Intersect).to_bezpath().area().abs()
    }

    fn spot_screen(shape: DotShape, angle: f64, clip: bool) -> Halftone {
        Halftone::of(&effect(json!({"frequency": 18, "angle": angle, "shape": format!("{shape:?}"), "clip": clip}))).unwrap()
    }

    #[test]
    fn halftone_outlines_omit_shared_cell_sides() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for angle in [0.0, 30.0] {
                let h = spot_screen(shape, angle, false);
                let cell = h.cell();
                let b = Rect::new(-10.0 * cell, -10.0 * cell, 10.0 * cell, 10.0 * cell);
                let samples = flat_art(b, 0.9, &h, |p| b.contains(p));
                let (layers, _) = h.layers(&samples, b, None);
                let path = layers[0].0.to_bezpath();
                let rot = Affine::rotate(angle.to_radians());
                let mut curves = 0;
                for segment in (rot.inverse() * path).segments() {
                    let points = match segment {
                        PathSeg::Line(s) => [s.p0, s.p0, s.p1, s.p1],
                        PathSeg::Quad(s) => [s.p0, s.p1, s.p1, s.p2],
                        PathSeg::Cubic(s) => [s.p0, s.p1, s.p2, s.p3],
                    };
                    let [p, _, _, q] = points;
                    if p.distance(q) < 1e-8 * cell || !b.inflate(-2.0 * cell, -2.0 * cell).contains(rot * p.midpoint(q)) {
                        continue;
                    }
                    let on_grid = |axis: fn(Point) -> f64| {
                        let fixed = (axis(p) / cell).round();
                        points.iter().all(|point| (axis(*point) / cell - fixed).abs() < 1e-8)
                    };
                    assert!(!on_grid(|p| p.x) && !on_grid(|p| p.y), "{shape:?} at {angle}° left a shared side at {segment:?}");
                    curves += usize::from(matches!(segment, PathSeg::Cubic(_)));
                }
                assert!(curves > 100, "{shape:?} at {angle}° lost the curved hole outlines");
            }
        }
    }

    #[test]
    fn joining_halftone_edges_keeps_ink_and_clipping() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let h = spot_screen(shape, 30.0, true);
            let cell = h.cell();
            let b = Rect::new(-8.4 * cell, -6.5 * cell, 8.5 * cell, 6.9 * cell);
            let hole = Rect::new(-1.6 * cell, -0.8 * cell, 1.7 * cell, 0.9 * cell);
            let samples = flat_art(b, 0.9, &h, |p| b.contains(p) && !hole.contains(p));
            let mut clip = shapes::rectangle(b).to_bezpath();
            clip.extend(shapes::rectangle(hole).to_bezpath());
            let outline = (clip, FillRule::EvenOdd);
            let screen = &h.screens()[0];
            let dots = screen_dots(&samples, b, cell, screen, shape, Screening::Am, Some(&outline));
            let before = merged(dots.into_iter().map(|d| d.0).collect(), Some(&outline)).to_bezpath();
            let (layers, _) = h.layers(&samples, b, Some(&outline));
            let after = layers[0].0.to_bezpath();
            assert!((before.area() - after.area()).abs() < 1e-6 * cell * cell, "{shape:?} changed the ink area");
            assert!(after.segments().count() < before.segments().count(), "{shape:?} retained every edge on clipped art");
            for y in -26..27 {
                for x in -34..35 {
                    let p = Point::new((f64::from(x) + 0.217) * cell / 4.0, (f64::from(y) + 0.731) * cell / 4.0);
                    assert_eq!(fill_contains(&before, FillRule::NonZero, p), fill_contains(&after, FillRule::NonZero, p), "{shape:?} at {p:?}");
                }
            }
        }
    }

    #[test]
    fn clipped_cells_join_their_untouched_neighbors() {
        use craft_geom::kurbo::ParamCurve;
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let h = spot_screen(shape, 0.0, true);
            let cell = h.cell();
            let b = Rect::new(-8.4 * cell, -6.5 * cell, 8.5 * cell, 6.9 * cell);
            let samples = flat_art(b, 0.9, &h, |p| b.contains(p));
            // A vertex on the left side just above the grid line between the clipped top row and
            // the row under it: clipping levels that line's sides with the vertex.
            let mut clip = BezPath::new();
            clip.move_to((b.x0, b.y0));
            clip.line_to((b.x1, b.y0));
            clip.line_to((b.x1, b.y1));
            clip.line_to((b.x0, b.y1));
            clip.line_to((b.x0, -6.0 * cell - 5e-7));
            clip.close_path();
            let outline = (clip, FillRule::NonZero);
            let screen = &h.screens()[0];
            let dots = screen_dots(&samples, b, cell, screen, shape, Screening::Am, Some(&outline));
            let before = merged(dots.into_iter().map(|d| d.0).collect(), Some(&outline)).to_bezpath();
            let (layers, _) = h.layers(&samples, b, Some(&outline));
            let after = layers[0].0.to_bezpath();
            assert!((before.area() - after.area()).abs() < 1e-5 * cell * cell, "{shape:?} changed the ink area");
            for segment in after.segments() {
                let (p, q) = (segment.start(), segment.end());
                let on_line = [p, q].iter().all(|p| (p.y / cell + 6.0).abs() < 1e-5);
                let middle = p.midpoint(q).x / cell;
                assert!(!on_line || p.distance(q) < 1e-6 * cell || !(-7.0..7.0).contains(&middle), "{shape:?} kept a seam at {segment:?}");
            }
        }
    }

    #[test]
    fn clipped_corner_holes_on_the_art_edge_match_the_inside() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for angle in [0.0, 45.0] {
                let h = spot_screen(shape, angle, true);
                let cell = h.cell();
                let rot = Affine::rotate(f64::to_radians(angle));
                // At 0° the edges run through the middle of a row and a column of cells.
                let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 14.5 * cell);
                let s = flat_art(b, 0.9, &h, |p| b.contains(p));
                let (layers, _) = h.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
                let path = &layers[0].0;
                // The cell-sized square of the screen around each cell corner inside the art: those
                // near the edge and those well inside it.
                let (mut edge, mut inner) = (vec![], vec![]);
                for m in -30..30 {
                    for n in -30..30 {
                        let window = shapes::rectangle(Rect::from_center_size(Point::new(f64::from(m) * cell, f64::from(n) * cell), (cell, cell)));
                        let window = window.transformed(rot);
                        let Some(wb) = window.control_bounds() else { continue };
                        if !b.inflate(1e-9, 1e-9).contains_rect(wb) {
                            continue;
                        }
                        let c = wb.center();
                        let from_edge = (c.x - b.x0).min(b.x1 - c.x).min(c.y - b.y0).min(b.y1 - c.y);
                        if from_edge < 1.5 * cell {
                            edge.push((c, dark_within(path, &window)));
                        } else if from_edge > 3.0 * cell && inner.is_empty() {
                            inner.push(dark_within(path, &window));
                        }
                    }
                }
                assert!(edge.len() >= 8 && !inner.is_empty(), "{shape:?} at {angle}°: {} edge, {} inner", edge.len(), inner.len());
                let inner = inner[0];
                assert!(inner > 0.5 * cell * cell && inner < cell * cell, "{shape:?} at {angle}°: {inner}");
                // The corners near the edge, inside the art, are as dark as those inside: no lighter
                // holes along the edges or at the art's corners.
                for (c, dark) in edge {
                    assert!((dark - inner).abs() < 0.02 * cell * cell, "{shape:?} at {angle}°, {c:?}: {dark} against {inner}");
                }
            }
        }
    }

    #[test]
    fn clipped_full_tone_art_is_solid_to_its_edges() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for angle in [0.0, 45.0] {
                let h = spot_screen(shape, angle, true);
                let cell = h.cell();
                let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
                let s = flat_art(b, 1.0, &h, |p| b.contains(p));
                let (layers, _) = h.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
                let dark = dark_in(&layers[0].0, b);
                assert!((dark - b.area()).abs() < 1e-3 * b.area(), "{shape:?} at {angle}°: {dark} of {}", b.area());
            }
        }
        // Unclipped, the white around the art is part of what the dots show: the edge cells are
        // lighter and leave holes inside the art.
        let h = spot_screen(DotShape::Euclidean, 0.0, false);
        let cell = h.cell();
        let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
        let (layers, _) = h.layers(&flat_art(b, 1.0, &h, |p| b.contains(p)), b, None);
        assert!(dark_in(&layers[0].0, b) < 0.99 * b.area());
    }

    #[test]
    fn clipped_art_thinner_than_the_sample_spacing_keeps_its_dots() {
        // A bar between two columns of sample points: none lies inside its outline, but the pixel
        // under the middle column is dark.
        let h = spot_screen(DotShape::Euclidean, 0.0, true);
        let cell = h.cell();
        let bar = Rect::new(5.28 * cell, 2.5 * cell, 5.42 * cell, 10.5 * cell);
        let s = flat_art(bar, 1.0, &h, |p| bar.contains(p));
        let (layers, _) = h.layers(&s, bar, Some(&(shapes::rectangle(bar).to_bezpath(), FillRule::NonZero)));
        let dark = layers.first().map_or(0.0, |l| dark_in(&l.0, bar));
        assert!(dark > 0.25 * bar.area(), "{dark} of {}", bar.area());
    }

    #[test]
    fn clipped_cmyk_screens_read_their_own_ink_inside_the_art() {
        // Full magenta inside the art and no ink around it: the magenta screen, turned 30° from the
        // black one, is solid to the outline and the other screens draw nothing.
        let h = Halftone { mono: false, ..spot_screen(DotShape::Euclidean, 45.0, true) };
        let cell = h.cell();
        let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
        let (region, scale) = h.plan(b).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let mut px = vec![0u8; w * hh * 4];
        for y in 0..hh {
            for x in 0..w {
                if b.contains(Point::new(region.x0 + (x as f64 + 0.5) / scale, region.y0 + (y as f64 + 0.5) / scale)) {
                    px[(y * w + x) * 4 + 1] = 255;
                }
            }
        }
        let s = Samples::new(px, (w, hh), region, scale, false, false).unwrap();
        let (layers, _) = h.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
        assert_eq!(layers.iter().map(|l| l.1).collect::<Vec<_>>(), [Color::cmyk(0.0, 1.0, 0.0, 0.0)]);
        let dark = dark_in(&layers[0].0, b);
        assert!((dark - b.area()).abs() < 1e-3 * b.area(), "{dark} of {}", b.area());
    }

    #[test]
    fn clipped_dots_from_the_art_take_its_color_at_the_edge() {
        // Red art on white: with Clip to Art the dots on its edge are as red as those inside it,
        // whether the shape reads its tone from inside the art (Euclidean, Elliptical) or from the
        // whole cell (Circle, Line).
        for (shape, angle) in [
            (DotShape::Euclidean, 0.0),
            (DotShape::Elliptical, 0.0),
            (DotShape::Merging, 0.0),
            (DotShape::Circle, 0.0),
            (DotShape::Circle, 45.0),
            (DotShape::Line, 0.0),
        ] {
            let h = Halftone { from_art: true, ..spot_screen(shape, angle, true) };
            let cell = h.cell();
            let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
            let (region, scale) = h.plan(b).unwrap();
            let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
            let mut px = vec![255u8; w * hh * 4];
            for y in 0..hh {
                for x in 0..w {
                    if b.contains(Point::new(region.x0 + (x as f64 + 0.5) / scale, region.y0 + (y as f64 + 0.5) / scale)) {
                        px[(y * w + x) * 4..][..3].copy_from_slice(&[200, 0, 0]);
                    }
                }
            }
            let s = Samples::new(px, (w, hh), region, scale, true, false).unwrap();
            let (layers, _) = h.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
            let colors: Vec<String> = layers.iter().map(|l| l.1.to_hex()).collect();
            assert_eq!(colors, ["#cc0000"], "{shape:?} at {angle}°");
            // The color leaves the dots as they are: the same dots as with one dot color.
            let (one, _) = Halftone { from_art: false, ..h.clone() }.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
            let (dark, one_dark) = (dark_in(&layers[0].0, b), dark_in(&one[0].0, b));
            let both = dark_within(&layers[0].0, &one[0].0);
            assert!(
                (dark - one_dark).abs() < 1e-6 * b.area() && (both - dark).abs() < 1e-6 * b.area(),
                "{shape:?} at {angle}°: {dark}, {one_dark}, {both}"
            );
        }
        // Unclipped, the white around the art still counts toward the edge dots' color: the dots
        // inside are black and those on the edge lighter.
        let h = Halftone { from_art: true, ..spot_screen(DotShape::Circle, 0.0, false) };
        let cell = h.cell();
        let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
        let (layers, _) = h.layers(&flat_art(b, 1.0, &h, |p| b.contains(p)), b, None);
        let colors: Vec<String> = layers.iter().map(|l| l.1.to_hex()).collect();
        assert!(colors.contains(&"#000000".to_string()) && colors.iter().any(|c| c != "#000000"), "{colors:?}");
    }

    #[test]
    fn clipped_art_thinner_than_the_sample_spacing_keeps_its_dot_colors() {
        // A black bar between two columns of sample points: none lies inside its outline, so the
        // dots on it take their color from all their samples, lightened by the white around it.
        let h = Halftone { from_art: true, ..spot_screen(DotShape::Circle, 0.0, true) };
        let cell = h.cell();
        let bar = Rect::new(5.28 * cell, 2.5 * cell, 5.42 * cell, 10.5 * cell);
        let s = flat_art(bar, 1.0, &h, |p| bar.contains(p));
        let (layers, _) = h.layers(&s, bar, Some(&(shapes::rectangle(bar).to_bezpath(), FillRule::NonZero)));
        let colors: Vec<String> = layers.iter().map(|l| l.1.to_hex()).collect();
        assert!(!colors.is_empty() && !colors.contains(&"#000000".to_string()), "{colors:?}");
    }

    /// The outlines the sampling reads: curves, a frame whose two contours turn the same way, the
    /// same with the inner one reversed, and two open contours (one closed by the next move, one by
    /// the end of the path), each placed off the sample grid.
    fn outlines(cell: f64) -> Vec<(&'static str, BezPath)> {
        let circle = shapes::ellipse(Rect::from_center_size(Point::new(8.3 * cell, 7.1 * cell), (9.4 * cell, 9.4 * cell))).to_bezpath();
        let (outer, hole) =
            (Rect::new(2.37 * cell, 2.41 * cell, 14.29 * cell, 13.63 * cell), Rect::new(6.21 * cell, 5.87 * cell, 10.43 * cell, 9.19 * cell));
        let mut frame = shapes::rectangle(outer).to_bezpath();
        frame.extend(shapes::rectangle(hole).to_bezpath());
        let mut reversed = shapes::rectangle(outer).to_bezpath();
        reversed.move_to((hole.x0, hole.y0));
        for p in [(hole.x0, hole.y1), (hole.x1, hole.y1), (hole.x1, hole.y0)] {
            reversed.line_to(p);
        }
        reversed.close_path();
        let mut open = BezPath::new();
        for r in [Rect::new(2.37 * cell, 2.41 * cell, 6.29 * cell, 6.63 * cell), Rect::new(8.21 * cell, 7.87 * cell, 13.43 * cell, 12.19 * cell)] {
            open.move_to((r.x0, r.y0));
            for p in [(r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)] {
                open.line_to(p);
            }
        }
        vec![("circle", circle), ("frame", frame), ("reversed hole", reversed), ("open", open)]
    }

    #[test]
    fn the_sampled_outline_matches_its_fill_at_every_sample_point() {
        use craft_geom::kurbo::ParamCurveNearest;
        let cell = 4.0;
        for angle in [0.0, 30.0] {
            let rot = Affine::rotate(f64::to_radians(angle));
            for (name, path) in outlines(cell) {
                for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                    let inside = Inside::new(&(path.clone(), rule), rot, cell, -8, 24);
                    let (mut ins, mut outs) = (0, 0);
                    for j in -8..=24 {
                        for i in -8..=24 {
                            let c = rot * Point::new((i as f64 + 0.5) * cell, (j as f64 + 0.5) * cell);
                            for (k, p) in Samples::cell_points(c, cell, rot).enumerate() {
                                // Points at the outline itself, within its flattening, are left out.
                                if path.segments().any(|seg| seg.nearest(p, 1e-6).distance_sq < (cell / 16.0).powi(2)) {
                                    continue;
                                }
                                let want = fill_contains(&path, rule, p);
                                assert_eq!(inside.contains(i, j, k), want, "{name} {rule:?} at {angle}°: cell {i}, {j} sample {k} at {p:?}");
                                if want { ins += 1 } else { outs += 1 }
                            }
                        }
                    }
                    assert!(ins > 100 && outs > 100, "{name} {rule:?} at {angle}°: {ins} in, {outs} out");
                }
            }
        }
    }

    #[test]
    fn clipped_tones_follow_the_fill_rule_of_the_outline() {
        // A frame: the hole is outside the art under even-odd, though both outlines turn the same way.
        let h = spot_screen(DotShape::Euclidean, 0.0, true);
        let cell = h.cell();
        let (outer, hole) =
            (Rect::new(2.5 * cell, 2.5 * cell, 16.5 * cell, 16.5 * cell), Rect::new(6.5 * cell, 6.5 * cell, 12.5 * cell, 12.5 * cell));
        let s = flat_art(outer, 1.0, &h, |p| outer.contains(p) && !hole.contains(p));
        let mut outline = shapes::rectangle(outer).to_bezpath();
        outline.extend(shapes::rectangle(hole).to_bezpath());
        let (layers, _) = h.layers(&s, outer, Some(&(outline, FillRule::EvenOdd)));
        let frame = outer.area() - hole.area();
        let dark = dark_in(&layers[0].0, outer);
        assert!((dark - frame).abs() < 1e-3 * frame, "{dark} of {frame}");
    }

    #[test]
    fn spot_shapes_make_dots_through_the_screen() {
        for shape in [DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let h = Halftone::of(&effect(json!({"frequency": 18, "shape": format!("{shape:?}")}))).unwrap();
            assert_eq!(h.shape, shape);
            let (s, b) = black_square(60.0, &h);
            let (layers, dots) = h.layers(&s, b, None);
            assert!(layers.len() == 1 && (150..=320).contains(&dots), "{shape:?}: {dots}");
        }
    }

    #[test]
    fn the_caps_refuse_too_many_cells() {
        let h = Halftone::of(&effect(json!({"frequency": 300}))).unwrap();
        assert!(h.plan(Rect::new(0.0, 0.0, 10_000.0, 10_000.0)).is_none());
        assert!(h.plan(Rect::new(0.0, 0.0, f64::INFINITY, 10.0)).is_none());
        assert!(h.plan(Rect::new(0.0, 0.0, 0.0, 10.0)).is_none());
        assert!(h.plan(Rect::new(0.0, 0.0, 40.0, 40.0)).is_some());
        assert!(Samples::new(vec![0; 3], (1, 1), Rect::new(0.0, 0.0, 1.0, 1.0), 1.0, true, false).is_none());
        assert!(Samples::new(vec![], (usize::MAX, 2), Rect::new(0.0, 0.0, 1.0, 1.0), 1.0, true, false).is_none());
    }

    #[test]
    fn the_group_takes_the_objects_identity() {
        let mut n = effect(json!({"clip": false, "frequency": 36}));
        n.opacity = 0.5;
        n.name = Some("art".into());
        let (object, g) = split(&n);
        assert!(!has_halftone(&object));
        assert_eq!((object.opacity, g.opacity, g.id, g.name.as_deref()), (1.0, 0.5, n.id, Some("art")));
        assert_eq!(reach(&n), 4.0);
        assert_eq!(reach(&effect(json!({}))), 0.0);
        // The group of a graph's copy of a design is marked as that copy; another object's is not.
        assert!(!g.extras().graph_design_art);
        n.extras_mut().graph_design_art = true;
        assert!(split(&n).1.extras().graph_design_art);
    }

    /// A level screen of `shape` at 18 lpi (4 pt cells), not clipped, with hybrid screening at a
    /// smallest dot of 10%.
    fn hybrid_screen(shape: DotShape) -> Halftone {
        let p = json!({"frequency": 18, "angle": 0, "shape": format!("{shape:?}"), "clip": false, "screening": "hybrid", "minDot": 10});
        Halftone::of(&effect(p)).unwrap()
    }

    /// The art of the hybrid tests: 30 by 30 cells of a level screen, and a window of 20 by 20 cells
    /// inside it, on the cell grid.
    const HYBRID_ART: Rect = Rect::new(0.0, 0.0, 120.0, 120.0);
    const HYBRID_WINDOW: Rect = Rect::new(20.0, 20.0, 100.0, 100.0);

    /// The dots `h` draws for flat art at `tone` over [`HYBRID_ART`].
    fn flat_dots(h: &Halftone, tone: f64) -> PathData {
        let s = flat_art(HYBRID_ART, tone, h, |p| HYBRID_ART.contains(p));
        let (layers, _) = h.layers(&s, HYBRID_ART, None);
        layers.into_iter().next().map_or_else(|| PathData::new(vec![]), |l| l.0)
    }

    /// The tone the art samples hold for `tone` (rounded to a byte, as [`flat_art`] writes it).
    fn sampled(tone: f64) -> f64 {
        1.0 - ((1.0 - tone) * 255.0).round() / 255.0
    }

    /// AM omits highlights below 1%; Hybrid retains their coverage with sparse dots.
    #[test]
    fn am_highlight_cutoff_and_hybrid_sparse_dots() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let hybrid = hybrid_screen(shape);
            let am = Halftone { screening: Screening::Am, ..hybrid.clone() };
            assert!(flat_dots(&am, 0.004).subpaths.is_empty(), "{shape:?}: AM omits the highlight");
            assert!(!flat_dots(&hybrid, 0.004).subpaths.is_empty(), "{shape:?}: Hybrid retains sparse dots");
            assert!(!flat_dots(&am, 0.012).subpaths.is_empty(), "{shape:?}: AM draws above the cutoff");
        }
    }

    #[test]
    fn hybrid_coverage_follows_the_tone_near_and_past_the_smallest_dot() {
        for shape in [DotShape::Circle, DotShape::Euclidean, DotShape::Merging] {
            let h = hybrid_screen(shape);
            // 0.008 is lighter than the lightest dot AM draws (MIN_TONE).
            for tone in [0.008, 0.03, 0.06, 0.095, 0.105, 0.5, 0.895, 0.905, 0.94, 0.97] {
                let dots = flat_dots(&h, tone);
                let coverage = dark_in(&dots, HYBRID_WINDOW) / HYBRID_WINDOW.area();
                assert!(coverage > 0.0 && (coverage - sampled(tone)).abs() < 0.006, "{shape:?} at {tone}: {coverage}");
            }
        }
    }

    /// Alternating dark and middle-tone cells have corners below the shadow threshold.
    /// Their unsnapped quarters must retain the cell tone for every clipped-dot shape.
    #[test]
    fn hybrid_unsnapped_quarters_preserve_mixed_tone_coverage() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond] {
            let h = Halftone { screening: Screening::Hybrid { min_dot: 0.2 }, ..hybrid_screen(shape) };
            let cell = h.cell();
            let (region, scale) = h.plan(HYBRID_ART).unwrap();
            let (w, height) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
            let mut px = vec![255u8; w * height * 4];
            for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = region.x0 + ((k % w) as f64 + 0.5) / scale;
                let tone: f64 = if (x / cell).floor().rem_euclid(2.0) == 0.0 { 0.988 } else { 0.502 };
                p[..3].fill(((1.0 - tone) * 255.0).round() as u8);
            }
            let samples = Samples::new(px, (w, height), region, scale, true, false).unwrap();
            let (layers, _) = h.layers(&samples, HYBRID_ART, None);
            let coverage = dark_in(&layers[0].0, HYBRID_WINDOW) / HYBRID_WINDOW.area();
            let expected = (sampled(0.988) + sampled(0.502)) / 2.0;
            assert!((coverage - expected).abs() < 0.006, "{shape:?}: {coverage}, expected {expected}");
        }
    }

    #[test]
    fn hybrid_screens_draw_the_same_dots_every_time() {
        let h = hybrid_screen(DotShape::Euclidean);
        for tone in [0.05, 0.95] {
            assert_eq!(flat_dots(&h, tone), flat_dots(&h, tone), "{tone}");
        }
    }

    #[test]
    fn hybrid_highlight_dots_keep_the_smallest_size() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            for min_dot in [10.0, 15.0] {
                let h = Halftone { screening: Screening::Hybrid { min_dot: min_dot / 100.0 }, ..hybrid_screen(shape) };
                let cell = h.cell();
                let dots = flat_dots(&h, 0.05);
                let (mut with, mut without) = (0, 0);
                for (i, j) in (5..10).flat_map(|i| (5..10).map(move |j| (i, j))) {
                    let dark = dark_in(&dots, Rect::new(i as f64 * cell, j as f64 * cell, (i + 1) as f64 * cell, (j + 1) as f64 * cell));
                    let share = dark / (cell * cell);
                    if share < 1e-6 {
                        without += 1;
                    } else {
                        assert!((share - min_dot / 100.0).abs() < 0.002, "{shape:?}, minDot {min_dot}: a dot of {share} in cell {i}, {j}");
                        with += 1;
                    }
                }
                assert!(with > 0 && without > 0, "{shape:?}, minDot {min_dot}: {with} cells with a dot, {without} without");
            }
        }
    }

    #[test]
    fn hybrid_shadow_holes_keep_the_smallest_size() {
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean, DotShape::Elliptical, DotShape::Merging] {
            let h = hybrid_screen(shape);
            let cell = h.cell();
            let dots = flat_dots(&h, 0.95);
            let (mut holes, mut solid) = (0, 0);
            // The window of one cell around each grid point holds that corner's hole.
            for (i, j) in (6..11).flat_map(|i| (6..11).map(move |j| (i, j))) {
                let (x, y) = (i as f64 * cell, j as f64 * cell);
                let light = cell * cell - dark_in(&dots, Rect::new(x - cell / 2.0, y - cell / 2.0, x + cell / 2.0, y + cell / 2.0));
                let share = light / (cell * cell);
                if share < 1e-6 {
                    solid += 1;
                } else {
                    assert!((share - 0.1).abs() < 0.002, "{shape:?}: a hole of {share} at grid point {i}, {j}");
                    holes += 1;
                }
            }
            assert!(holes > 0 && solid > 0, "{shape:?}: {holes} corners with a hole, {solid} without");
        }
    }

    #[test]
    fn hybrid_holes_are_whole_where_shadow_tones_change_from_cell_to_cell() {
        // Columns of cells at 86% and 99%: each corner, at 92.5%, is past 1 − 10%, while the
        // lighter cells around it are not, and they still draw a hole there whole or not at all.
        for shape in [DotShape::Circle, DotShape::Ellipse, DotShape::Diamond, DotShape::Euclidean] {
            let h = hybrid_screen(shape);
            let cell = h.cell();
            let (region, scale) = h.plan(HYBRID_ART).unwrap();
            let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
            let mut px = vec![255u8; w * hh * 4];
            for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = region.x0 + ((k % w) as f64 + 0.5) / scale;
                let tone: f64 = if (x / cell).floor().rem_euclid(2.0) == 0.0 { 0.86 } else { 0.99 };
                p[..3].fill(((1.0 - tone) * 255.0).round() as u8);
            }
            let s = Samples::new(px, (w, hh), region, scale, true, false).unwrap();
            let (layers, _) = h.layers(&s, HYBRID_ART, None);
            let dots = &layers[0].0;
            let (mut holes, mut solid) = (0, 0);
            for (i, j) in (6..11).flat_map(|i| (6..11).map(move |j| (i, j))) {
                let (x, y) = (i as f64 * cell, j as f64 * cell);
                let light = cell * cell - dark_in(dots, Rect::new(x - cell / 2.0, y - cell / 2.0, x + cell / 2.0, y + cell / 2.0));
                let share = light / (cell * cell);
                if share < 1e-6 {
                    solid += 1;
                } else {
                    assert!(share > 0.099, "{shape:?}: a hole of {share} at grid point {i}, {j}");
                    holes += 1;
                }
            }
            assert!(holes > 0 && solid > 0, "{shape:?}: {holes} corners with a hole, {solid} without");
        }
    }

    #[test]
    fn hybrid_cmyk_screens_each_follow_their_own_ink() {
        // 5% cyan and 95% magenta: the cyan screen draws the smallest dots in some cells, the
        // magenta one the smallest holes on some corners, each covering its own ink.
        let h = Halftone { mono: false, ..hybrid_screen(DotShape::Circle) };
        let (region, scale) = h.plan(HYBRID_ART).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let s = Samples::new([13u8, 242, 0, 0].repeat(w * hh), (w, hh), region, scale, false, false).unwrap();
        let (layers, _) = h.layers(&s, HYBRID_ART, None);
        assert_eq!(layers.iter().map(|l| l.1).collect::<Vec<_>>(), [Color::cmyk(0.0, 1.0, 0.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)]);
        for ((path, ink), want) in layers.iter().zip([242.0 / 255.0, 13.0 / 255.0]) {
            let coverage = dark_in(path, HYBRID_WINDOW) / HYBRID_WINDOW.area();
            assert!((coverage - want).abs() < 0.01, "{ink:?}: {coverage} for {want}");
        }
        let cyan = &layers[1].0;
        let cells = HYBRID_WINDOW.area() / (h.cell() * h.cell());
        let dots = cyan.subpaths.iter().filter(|sp| HYBRID_WINDOW.contains(sp.anchors[0].p)).count() as f64;
        assert!(dots < 0.8 * cells, "cyan has {dots} dots for {cells} cells");
    }

    #[test]
    fn halftone_from_art_preserves_display_rgb_in_working_space() {
        use vectorcraft_color::cms;
        // Multiples of 17 lie exactly on the 15-step color quantization grid.
        let rgb = [204u8, 68, 34];
        let want = rgb.map(|v| f32::from(v) / 255.0);
        for profile in [cms::SRGB, cms::PROPHOTO_RGB] {
            let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
            cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
                if profile == cms::PROPHOTO_RGB {
                    let misread = Color::rgb8(rgb[0], rgb[1], rgb[2]).to_rgb();
                    assert!(misread.iter().zip(want).any(|(a, b)| (a - b).abs() > 5.0 / 255.0), "{misread:?}");
                }
                let h = Halftone { mono: true, from_art: true, screening: Screening::Am, ..spot_screen(DotShape::Circle, 0.0, true) };
                let b = Rect::new(0.0, 0.0, 48.0, 48.0);
                let (region, scale) = h.plan(b).unwrap();
                let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
                let samples = Samples::new([rgb[0], rgb[1], rgb[2], 255].repeat(w * hh), (w, hh), region, scale, true, false).unwrap();
                let outline = (shapes::rectangle(b).to_bezpath(), FillRule::NonZero);
                let (layers, count) = h.layers(&samples, b, Some(&outline));
                assert!(count > 0);
                assert_eq!(layers.len(), 1);
                let (path, color) = &layers[0];
                assert!(!path.is_empty());
                assert!(matches!(color, Color::Rgb { .. }));
                let shown = color.to_rgb();
                assert!(shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{profile}: {shown:?} vs {want:?}");
                let fixed_color = h.color;
                let (fixed, fixed_count) = Halftone { from_art: false, ..h }.layers(&samples, b, Some(&outline));
                assert_eq!(fixed_count, count);
                assert_eq!(fixed.len(), 1);
                assert_eq!(fixed[0].1, fixed_color);
                let area = dark_in(path, b);
                assert!(area > 0.0 && (area - dark_in(&fixed[0].0, b)).abs() < 1e-6 * b.area());
            });
        }
    }

    #[test]
    fn hybrid_clipped_dots_from_the_art_take_its_color_at_the_edge() {
        // Dark red art on white, dark enough for hybrid holes: with Clip to Art the dots on its edge
        // take the art's red with no white mixed in, and the color leaves the dots as they are.
        for (shape, angle) in [(DotShape::Circle, 0.0), (DotShape::Diamond, 45.0)] {
            let h = Halftone { from_art: true, screening: Screening::Hybrid { min_dot: 0.1 }, ..spot_screen(shape, angle, true) };
            let cell = h.cell();
            let b = Rect::new(2.5 * cell, 2.5 * cell, 14.5 * cell, 10.5 * cell);
            let (region, scale) = h.plan(b).unwrap();
            let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
            let mut px = vec![255u8; w * hh * 4];
            for y in 0..hh {
                for x in 0..w {
                    if b.contains(Point::new(region.x0 + (x as f64 + 0.5) / scale, region.y0 + (y as f64 + 0.5) / scale)) {
                        px[(y * w + x) * 4..][..3].copy_from_slice(&[30, 0, 0]);
                    }
                }
            }
            let s = Samples::new(px, (w, hh), region, scale, true, false).unwrap();
            let outline = (shapes::rectangle(b).to_bezpath(), FillRule::NonZero);
            let (layers, _) = h.layers(&s, b, Some(&outline));
            let colors: Vec<String> = layers.iter().map(|l| l.1.to_hex()).collect();
            assert!(colors.len() == 1 && colors[0] != "#000000" && colors[0].ends_with("0000"), "{shape:?} at {angle}°: {colors:?}");
            let (one, _) = Halftone { from_art: false, ..h.clone() }.layers(&s, b, Some(&outline));
            let (dark, one_dark) = (dark_in(&layers[0].0, b), dark_in(&one[0].0, b));
            let both = dark_within(&layers[0].0, &one[0].0);
            assert!(
                dark < 0.99 * b.area() && (dark - one_dark).abs() < 1e-6 * b.area() && (both - dark).abs() < 1e-6 * b.area(),
                "{shape:?} at {angle}°: {dark}, {one_dark}, {both} of {}",
                b.area()
            );
        }
    }

    const SHAPES: [DotShape; 8] = [
        DotShape::Circle,
        DotShape::Ellipse,
        DotShape::Square,
        DotShape::Diamond,
        DotShape::Line,
        DotShape::Euclidean,
        DotShape::Elliptical,
        DotShape::Merging,
    ];

    /// The samples of gray art of `tone` in `outline` on white paper, with smooth edges as the
    /// renderer draws them, and how much of each pixel the outline covers.
    fn smooth_art(bounds: Rect, outline: &BezPath, h: &Halftone, tone: impl Fn(Point) -> f64) -> (Samples, Vec<u8>) {
        const PARTS: usize = 4;
        let (region, scale) = h.plan(bounds).unwrap();
        let (w, hh) = ((region.width() * scale).round() as usize, (region.height() * scale).round() as usize);
        let (mut px, mut coverage) = (vec![], vec![]);
        for y in 0..hh {
            for x in 0..w {
                let (mut sum, mut inside) = (0.0, 0u32);
                for k in 0..PARTS * PARTS {
                    let part = |at: usize, k: usize| (at as f64 + (k as f64 + 0.5) / PARTS as f64) / scale;
                    let p = Point::new(region.x0 + part(x, k % PARTS), region.y0 + part(y, k / PARTS));
                    if fill_contains(outline, FillRule::NonZero, p) {
                        inside += 1;
                        sum += tone(p);
                    }
                }
                let share = |v: f64| v / (PARTS * PARTS) as f64 * 255.0;
                let v = (255.0 - share(sum)).round() as u8;
                px.extend([v, v, v, 255]);
                coverage.push(share(f64::from(inside)).round() as u8);
            }
        }
        (Samples::new(px, (w, hh), region, scale, true, h.invert).unwrap(), coverage)
    }

    /// A rectangle 16 by 9 cells of `h`, turned 17° and set off the grid.
    fn slanted(h: &Halftone) -> (Rect, BezPath) {
        let cell = h.cell();
        let turn = Affine::translate((3.3 * cell, 5.7 * cell)) * Affine::rotate(f64::to_radians(17.0));
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 16.0 * cell, 9.0 * cell)).transformed(turn);
        (path.bounds().unwrap(), path.to_bezpath())
    }

    #[test]
    fn paper_beside_the_art_does_not_lighten_its_edge_dots() {
        for shape in SHAPES {
            for angle in [0.0, 30.0, 45.0] {
                let h = spot_screen(shape, angle, true);
                let (b, path) = slanted(&h);
                let outline = (path.clone(), FillRule::NonZero);
                let (samples, coverage) = smooth_art(b, &path, &h, |_| 1.0);
                let (layers, _) = h.layers(&samples.within(&coverage, &[]).unwrap(), b, Some(&outline));
                let (dark, full) = (dark_within(&layers[0].0, &PathData::from_bezpath(&path)), path.area().abs());
                assert!((dark - full).abs() < 1e-3 * full, "{shape:?} at {angle}°: {dark} of {full}");
            }
        }
    }

    #[test]
    fn scattered_dots_leave_no_holes_at_the_edge_of_black_art() {
        let h = Halftone { screening: Screening::Scattered { spread: 0.5, seed: 0 }, ..spot_screen(DotShape::Circle, 0.0, true) };
        let (b, path) = slanted(&h);
        let (samples, coverage) = smooth_art(b, &path, &h, |_| 1.0);
        let (layers, _) = h.layers(&samples.within(&coverage, &[]).unwrap(), b, Some(&(path.clone(), FillRule::NonZero)));
        let (dark, full) = (dark_within(&layers[0].0, &PathData::from_bezpath(&path)), path.area().abs());
        assert!((dark - full).abs() < 1e-3 * full, "{dark} of {full}");
    }

    /// Transparency lightens the art itself, so the tone stays the same up to the edge.
    #[test]
    fn half_tone_art_keeps_its_tone_to_the_edge() {
        let h = spot_screen(DotShape::Square, 30.0, true);
        let (cell, (b, path)) = (h.cell(), slanted(&h));
        let (samples, coverage) = smooth_art(b, &path, &h, |_| 0.5);
        let samples = samples.within(&coverage, &[]).unwrap();
        let dots = screen_dots(&samples, b, cell, &h.screens()[0], h.shape, h.screening, Some(&(path.clone(), FillRule::NonZero)));
        let reaching = dots.iter().filter(|(_, c, _)| fill_contains(&path, FillRule::NonZero, *c));
        let tones: Vec<f64> = reaching.map(|(dot, ..)| dot.to_bezpath().area().abs() / (cell * cell)).collect();
        assert!(tones.len() > 100, "{}", tones.len());
        assert!(tones.iter().all(|t| (t - 0.5).abs() < 0.02), "{tones:?}");
    }

    #[test]
    fn overlapping_half_tone_fills_keep_their_edge_dot_tone() {
        let coverage = [255, 128, 0];
        let share = f64::from(coverage[1]) / 255.0;
        let edge = (128.0 + (255.0 - 128.0) * (1.0 - share).powi(2)).round() as u8;
        let px = vec![128, 128, 128, 255, edge, edge, edge, 255, 255, 255, 255, 255];
        let bounds = Rect::new(0.0, 0.0, 1.0 + share, 1.0);
        let samples = Samples::new(px, (3, 1), Rect::new(0.0, 0.0, 3.0, 1.0), 1.0, true, false).unwrap().within(&coverage, &[bounds; 2]).unwrap();
        let outline = (shapes::rectangle(bounds).to_bezpath(), FillRule::NonZero);
        let h = spot_screen(DotShape::Square, 0.0, true);
        let dots = screen_dots(&samples, bounds, 1.0, &h.screens()[0], h.shape, h.screening, Some(&outline));
        let (dot, ..) = dots.iter().find(|(_, c, _)| *c == Point::new(1.5, 0.5)).unwrap();
        let tone = dot.to_bezpath().area().abs();
        assert!((tone - 0.5).abs() < 0.02, "{tone}");
    }

    #[test]
    fn a_single_paint_keeps_its_dark_edge() {
        let coverage = [255, 128, 0];
        let px = vec![128, 128, 128, 255, 159, 159, 159, 255, 255, 255, 255, 255];
        // Another paint away from it changes nothing.
        for paints in [vec![], vec![Rect::new(0.0, 0.0, 1.5, 1.0), Rect::new(9.0, 0.0, 12.0, 1.0)]] {
            let samples = Samples::new(px.clone(), (3, 1), Rect::new(0.0, 0.0, 3.0, 1.0), 1.0, true, false).unwrap();
            assert_eq!(&samples.within(&coverage, &paints).unwrap().px[4..8], &[64, 64, 64, 255]);
        }
    }

    #[test]
    fn a_gradient_has_no_edge_dot_lighter_than_its_own_step() {
        let h = spot_screen(DotShape::Square, 45.0, true);
        let (cell, (b, path)) = (h.cell(), slanted(&h));
        let tone = |p: Point| ((b.x1 - p.x) / b.width()).clamp(0.0, 1.0);
        let (samples, coverage) = smooth_art(b, &path, &h, tone);
        let samples = samples.within(&coverage, &[]).unwrap();
        let dots = screen_dots(&samples, b, cell, &h.screens()[0], h.shape, h.screening, Some(&(path.clone(), FillRule::NonZero)));
        let step = cell / b.width();
        let mut seen = 0;
        for (dot, c, _) in dots.iter().filter(|(_, c, _)| fill_contains(&path, FillRule::NonZero, *c)) {
            let drawn = dot.to_bezpath().area().abs() / (cell * cell);
            assert!((drawn - tone(*c)).abs() < step + 0.02, "{drawn} for {} at {c:?}", tone(*c));
            seen += 1;
        }
        assert!(seen > 100, "{seen}");
    }

    #[test]
    fn coverage_of_another_size_is_refused() {
        let (samples, _) = black_square(20.0, &spot_screen(DotShape::Circle, 0.0, true));
        assert!(samples.within(&[255; 3], &[]).is_none());
    }

    /// Black one level off draws no pinholes, and a tone with holes of 1% or more keeps them.
    #[test]
    fn am_closes_holes_of_less_than_a_hundredth() {
        let b = Rect::new(20.0, 20.0, 100.0, 100.0);
        for shape in SHAPES {
            for angle in [0.0, 30.0] {
                let h = spot_screen(shape, angle, true);
                let dark = |tone: f64| {
                    let s = flat_art(b, tone, &h, |p| b.contains(p));
                    let (layers, _) = h.layers(&s, b, Some(&(shapes::rectangle(b).to_bezpath(), FillRule::NonZero)));
                    dark_in(&layers[0].0, b) / b.area()
                };
                let (closed, open) = (dark(1.0 - 1.0 / 255.0), dark(1.0 - 6.0 / 255.0));
                assert!((closed - 1.0).abs() < 1e-3, "{shape:?} at {angle}°: {closed}");
                assert!(open < 0.99, "{shape:?} at {angle}°: {open}");
            }
        }
    }

    #[test]
    fn square_and_line_screens_ignore_hybrid_screening() {
        for shape in [DotShape::Square, DotShape::Line] {
            let am = Halftone { screening: Screening::Am, ..hybrid_screen(shape) };
            assert_eq!(flat_dots(&hybrid_screen(shape), 0.05), flat_dots(&am, 0.05), "{shape:?}");
        }
    }

    /// Each pixel sampled is a step of 3D geometry, and each cell of each screen 256. A screen at an
    /// angle has the cells of the box around the turned region, scattered dots those of the region.
    #[test]
    fn a_halftone_counts_its_pixels_and_cells() {
        let within = |region: Rect, params: Value| {
            let h = Halftone::of(&effect(params)).unwrap();
            let before = vectorcraft_three_d::geometry_work();
            h.count_work(region, 2.0);
            vectorcraft_three_d::geometry_work() - before
        };
        let steps = |params: Value| within(Rect::new(0.0, 0.0, 40.0, 40.0), params);
        // Cells of 4 pt: 100 of them.
        assert_eq!(steps(json!({"frequency": 18, "angle": 0})), 80 * 80 + 100 * 256);
        assert_eq!(steps(json!({"frequency": 18, "screening": "scattered"})), 80 * 80 + 100 * 256);
        assert_eq!(steps(json!({"frequency": 18, "mode": "cmyk", "screening": "scattered"})), 80 * 80 + 4 * 100 * 256);
        // The grids of the four inks at 0°, 15°, 45° and 75°.
        assert!(steps(json!({"frequency": 18, "mode": "cmyk"})) > 80 * 80 + 550 * 256);
        // A strip of 100 cells lies across a grid of about 5,100 at 45°.
        let strip = Rect::new(0.0, 0.0, 400.0, 4.0);
        assert_eq!(within(strip, json!({"frequency": 18, "angle": 0})), 800 * 8 + 100 * 256);
        assert!(within(strip, json!({"frequency": 18, "angle": 45})) > 5_000 * 256);
    }

    #[test]
    fn screening_values_are_read_and_brought_into_range() {
        let of = |p: Value| Halftone::of(&effect(p)).unwrap().screening;
        assert_eq!(of(json!({})), Screening::Am);
        assert_eq!(of(json!({"screening": "HYBRID"})), Screening::Hybrid { min_dot: 0.1 });
        assert_eq!(of(json!({"screening": "hybrid", "minDot": 60})), Screening::Hybrid { min_dot: 0.2 });
        assert_eq!(of(json!({"screening": "hybrid", "minDot": 0})), Screening::Hybrid { min_dot: 0.01 });
        assert_eq!(of(json!({"screening": "fm", "minDot": 15})), Screening::Am);
        let wide = ScreeningSettings { min_dot: 25.0, ..Default::default() };
        assert_eq!(Screening::parse("hybrid", wide), None);
        assert_eq!(Screening::parse("am", wide), Some(Screening::Am));
    }
}
